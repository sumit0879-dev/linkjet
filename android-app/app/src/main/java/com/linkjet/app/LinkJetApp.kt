package com.linkjet.app

import android.app.Application
import android.content.Context
import android.net.Network
import android.net.Uri
import android.os.Build
import android.os.ParcelFileDescriptor
import com.linkjet.app.share.DirectShareManager
import com.linkjet.app.storage.AndroidStorageBridge
import com.linkjet.app.update.AppUpdater
import com.linkjet.app.update.ReleaseUpdate
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import uniffi.linkjet_core.AndroidBridge
import uniffi.linkjet_core.EngineEventListener
import uniffi.linkjet_core.FfiEngineEvent
import uniffi.linkjet_core.FfiPeerInfo
import uniffi.linkjet_core.FfiTransferRecord
import uniffi.linkjet_core.LinkJetEngineHandle
import java.io.File

enum class ThemeId(
    val id: String,
    val label: String,
    val isLight: Boolean,
    val swatchColor: Long
) {
    MIDNIGHT_JET("midnight", "Midnight Jet", false, 0xFF38BDF8),
    SOLAR_AMBER("amber", "Solar Amber", false, 0xFFF59E0B),
    EMERALD_PULSE("emerald", "Emerald Pulse", false, 0xFF10B981),
    CRIMSON_VELOCITY("crimson", "Crimson Velocity", false, 0xFFF43F5E),
    DAYLIGHT_CRISP("daylight", "Daylight Crisp", true, 0xFF2563EB);

    companion object {
        fun fromId(raw: String?): ThemeId = entries.firstOrNull { it.id == raw } ?: MIDNIGHT_JET
    }
}

sealed interface UpdateUiState {
    data object Idle : UpdateUiState
    data object Checking : UpdateUiState
    data object UpToDate : UpdateUiState
    data class Available(val release: ReleaseUpdate) : UpdateUiState
    data class Downloading(val progress: Float) : UpdateUiState
    data class Error(val message: String) : UpdateUiState
}

data class ActiveTransferUi(
    val transferId: String,
    val bytesDone: Long,
    val totalBytes: Long,
    val speedMbps: Double,
    val outgoing: Boolean
)

data class PinPromptUi(
    val sessionId: String,
    val peerName: String,
    val displayPin: String?,
    val errorHint: String? = null
)

data class LinkJetUiState(
    val isListening: Boolean = false,
    val listenerWantedByUser: Boolean = true,
    val deviceName: String = "",
    val pairedPeer: FfiPeerInfo? = null,
    val discoveredPeers: List<FfiPeerInfo> = emptyList(),
    val saveFolderLabel: String? = null,
    val destinationConfigured: Boolean = false,
    val useSubfolder: Boolean = false,
    val activeTransfer: ActiveTransferUi? = null,
    val recentTransfers: List<FfiTransferRecord> = emptyList(),
    val pinPrompt: PinPromptUi? = null,
    val statusBanner: String? = null,
    val statusIsError: Boolean = false,
    val themeId: ThemeId = ThemeId.MIDNIGHT_JET,
    val updateUi: UpdateUiState = UpdateUiState.Idle,
    val showWhatsNew: Boolean = false,
    val whatsNewNotes: String = LinkJetApp.defaultWhatsNewNotes(),
    val preparingSend: Boolean = false,
    val isPairing: Boolean = false
)

class LinkJetApp : Application() {

    lateinit var storageBridge: AndroidStorageBridge
        private set

    lateinit var engine: LinkJetEngineHandle
        private set

    val appScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private val prefs by lazy { getSharedPreferences("linkjet_prefs", Context.MODE_PRIVATE) }

    private val _uiState = MutableStateFlow(LinkJetUiState())
    val uiState: StateFlow<LinkJetUiState> = _uiState.asStateFlow()

    private val _alerts = MutableSharedFlow<FfiEngineEvent>(extraBufferCapacity = 256)
    val alerts = _alerts.asSharedFlow()

    private val listenerMutex = Mutex()
    private val refreshMutex = Mutex()

    @Volatile
    private var activeWifiNetwork: Network? = null

    @Volatile
    private var lanProbeIps: List<String> = emptyList()

    @Volatile
    private var lastShortcutPeerName: String? = null

    @Volatile
    private var lastTerminalTransferId: String? = null

    @Volatile
    private var lastAlertProgressMs: Long = 0L

    @Volatile
    private var autoCheckedUpdatesOnce: Boolean = false

    override fun onCreate() {
        super.onCreate()
        storageBridge = AndroidStorageBridge(this)

        val coreDir = File(filesDir, "linkjet_core").apply { mkdirs() }
        val configExists = File(coreDir, "config.json").exists()
        val dataDir = coreDir.absolutePath
        val deviceName = "${Build.MANUFACTURER} ${Build.MODEL}".trim()

        val savedTheme = ThemeId.fromId(prefs.getString(KEY_THEME, null))
        val wantedListener = prefs.getBoolean(KEY_LISTENER_WANTED, true)
        val prevVersion = prefs.getString(KEY_LAST_SEEN_VERSION, null)
        val isUpgrade = prevVersion != BuildConfig.VERSION_NAME &&
            (prevVersion != null || configExists || storageBridge.getSaveTreeUri() != null)
        if (prevVersion == null && !isUpgrade) {
            prefs.edit().putString(KEY_LAST_SEEN_VERSION, BuildConfig.VERSION_NAME).apply()
        }

        val bridge = object : AndroidBridge {
            override fun bindSocketFd(fd: Int): Boolean {
                val net = activeWifiNetwork ?: return false
                return try {
                    ParcelFileDescriptor.fromFd(fd).use { pfd ->
                        net.bindSocket(pfd.fileDescriptor)
                    }
                    true
                } catch (_: Throwable) {
                    false
                }
            }

            override fun getLanProbeIps(): List<String> = lanProbeIps

            override fun isDestinationConfigured(): Boolean {
                return storageBridge.isDestinationConfigured()
            }

            override fun commitStagedFile(
                stagedPath: String,
                relPath: String,
                useSubfolder: Boolean
            ): String? {
                return storageBridge.commitStagedFile(stagedPath, relPath, useSubfolder)
            }
        }

        val listener = object : EngineEventListener {
            override fun onEvent(event: FfiEngineEvent) {
                handleCoreEvent(event)
            }
        }

        engine = LinkJetEngineHandle(dataDir, deviceName, listener, bridge)

        _uiState.update {
            it.copy(
                themeId = savedTheme,
                listenerWantedByUser = wantedListener,
                deviceName = deviceName,
                showWhatsNew = isUpgrade,
                whatsNewNotes = defaultWhatsNewNotes()
            )
        }

        refreshStateFromEngineAsync()

        if (isUpgrade) {
            fetchCurrentReleaseNotesAsync()
        }
    }

    fun updateWifiNetwork(network: Network?, probeIps: List<String>) {
        val networkChanged = activeWifiNetwork != network
        activeWifiNetwork = network
        lanProbeIps = probeIps
        if (_uiState.value.isListening) {
            appScope.launch {
                if (networkChanged) {
                    runCatching { engine.onNetworkChanged() }
                }
                runCatching { engine.triggerDiscovery() }
            }
        }
    }

    suspend fun ensureListeningStarted() {
        listenerMutex.withLock {
            engine.startListening()
            _uiState.update { it.copy(isListening = true) }
            refreshStateFromEngineSync()
        }
    }

    suspend fun ensureListeningStopped() {
        listenerMutex.withLock {
            runCatching { engine.stopListening() }
            _uiState.update { it.copy(isListening = false, activeTransfer = null) }
            refreshStateFromEngineSync()
        }
    }

    fun setListeningState(listening: Boolean) {
        _uiState.update { it.copy(isListening = listening) }
        refreshStateFromEngineAsync()
    }

    fun setUserWantedListener(wanted: Boolean) {
        prefs.edit().putBoolean(KEY_LISTENER_WANTED, wanted).apply()
        _uiState.update { it.copy(listenerWantedByUser = wanted) }
    }

    fun setTheme(themeId: ThemeId) {
        prefs.edit().putString(KEY_THEME, themeId.id).apply()
        _uiState.update { it.copy(themeId = themeId) }
    }

    fun openWhatsNew() {
        _uiState.update { it.copy(showWhatsNew = true) }
        fetchCurrentReleaseNotesAsync()
    }

    fun dismissWhatsNew() {
        prefs.edit().putString(KEY_LAST_SEEN_VERSION, BuildConfig.VERSION_NAME).apply()
        _uiState.update { it.copy(showWhatsNew = false) }
    }

    private fun fetchCurrentReleaseNotesAsync() {
        appScope.launch {
            runCatching {
                AppUpdater.fetchReleaseChangelog("v${BuildConfig.VERSION_NAME}")
            }.onSuccess { notes ->
                if (!notes.isNullOrBlank()) {
                    _uiState.update { it.copy(whatsNewNotes = notes) }
                }
            }
        }
    }

    fun refreshStateFromEngineAsync() {
        appScope.launch {
            refreshStateFromEngineSync()
        }
    }

    private suspend fun refreshStateFromEngineSync() {
        refreshMutex.withLock {
            val settings = engine.getSettings()
            val paired = engine.getPairedPeer()
            val discovered = engine.getDiscoveredPeers()
            val recent = engine.getRecentTransfers()
            val destOk = storageBridge.isDestinationConfigured()
            val folderLabel = storageBridge.getSaveFolderLabel()

            val pairedName = paired?.deviceName
            if (pairedName != lastShortcutPeerName) {
                lastShortcutPeerName = pairedName
                if (pairedName != null) {
                    DirectShareManager.publishPairedLaptop(this, pairedName)
                } else {
                    DirectShareManager.clearShortcuts(this)
                }
            }

            _uiState.update {
                it.copy(
                    deviceName = settings.deviceName,
                    pairedPeer = paired,
                    discoveredPeers = discovered,
                    saveFolderLabel = folderLabel,
                    destinationConfigured = destOk,
                    useSubfolder = settings.useLinkjetSubfolder,
                    recentTransfers = recent
                )
            }
        }
    }

    fun setDeviceName(name: String) {
        appScope.launch {
            runCatching {
                engine.setDeviceName(name)
                refreshStateFromEngineSync()
                showSuccessBanner("Device name updated.")
            }.onFailure { err ->
                showErrorBanner(err.message ?: "Invalid device name")
            }
        }
    }

    fun setSaveFolderUri(uri: Uri) {
        appScope.launch {
            runCatching {
                storageBridge.setSaveTreeUri(uri)
                engine.setSaveDir(uri.toString())
                refreshStateFromEngineSync()
                showSuccessBanner("Save folder updated.")
            }.onFailure { err ->
                showErrorBanner("Folder error: ${err.message}")
            }
        }
    }

    fun setUseSubfolder(enabled: Boolean) {
        appScope.launch {
            runCatching {
                engine.setUseSubfolder(enabled)
                refreshStateFromEngineSync()
            }.onFailure { err ->
                showErrorBanner("Subfolder toggle failed: ${err.message}")
            }
        }
    }

    fun startPairing(peerId: String) {
        if (_uiState.value.isPairing) return
        _uiState.update { it.copy(isPairing = true) }
        appScope.launch {
            runCatching { engine.startPairing(peerId) }
                .onFailure { err ->
                    _uiState.update { it.copy(isPairing = false) }
                    showErrorBanner("Pairing error: ${err.message}")
                }
        }
    }

    fun submitPin(sessionId: String, pin: String) {
        appScope.launch {
            runCatching { engine.submitPairPin(sessionId, pin) }
                .onFailure { err -> showErrorBanner("Pairing error: ${err.message}") }
        }
    }

    fun cancelPairing(sessionId: String) {
        _uiState.update { it.copy(pinPrompt = null, isPairing = false) }
        appScope.launch {
            runCatching { engine.cancelPairing(sessionId) }
        }
    }

    fun unpair() {
        appScope.launch {
            runCatching { engine.unpair() }
                .onFailure { err -> showErrorBanner("Unpair failed: ${err.message}") }
        }
    }

    fun clearHistory() {
        appScope.launch {
            runCatching {
                engine.clearTransferHistory()
                refreshStateFromEngineSync()
                showSuccessBanner("Transfer history cleared.")
            }.onFailure { err ->
                showErrorBanner("Failed to clear history: ${err.message}")
            }
        }
    }

    fun sendFiles(uris: List<Uri>) {
        if (uris.isEmpty()) return
        appScope.launch {
            _uiState.update { it.copy(preparingSend = true) }
            try {
                val items = storageBridge.openOutgoingFdItems(uris)
                if (items.isNotEmpty()) {
                    engine.sendFdItems(items)
                }
            } catch (t: Throwable) {
                showErrorBanner("Send files failed: ${t.message}")
            } finally {
                _uiState.update { it.copy(preparingSend = false) }
            }
        }
    }

    fun sendFolder(treeUri: Uri) {
        appScope.launch {
            _uiState.update { it.copy(preparingSend = true) }
            try {
                val items = storageBridge.openOutgoingFolderTree(treeUri)
                if (items.isEmpty()) {
                    throw IllegalStateException("Selected folder contains no files")
                }
                engine.sendFdItems(items)
            } catch (t: Throwable) {
                showErrorBanner("Send folder failed: ${t.message}")
            } finally {
                _uiState.update { it.copy(preparingSend = false) }
            }
        }
    }

    fun cancelActiveTransfer() {
        appScope.launch {
            runCatching { engine.cancelTransfer() }
        }
    }

    fun triggerDiscovery() {
        appScope.launch {
            runCatching { engine.triggerDiscovery() }
        }
    }

    fun checkUpdatesIfNotChecked() {
        if (autoCheckedUpdatesOnce) return
        autoCheckedUpdatesOnce = true
        checkUpdates(silentOnFailure = true)
    }

    fun checkUpdates(silentOnFailure: Boolean = false) {
        if (_uiState.value.updateUi is UpdateUiState.Checking ||
            _uiState.value.updateUi is UpdateUiState.Downloading
        ) {
            return
        }
        _uiState.update { it.copy(updateUi = UpdateUiState.Checking) }
        appScope.launch {
            val res = runCatching { AppUpdater.checkLatestRelease() }
            _uiState.update { st ->
                st.copy(
                    updateUi = res.fold(
                        onSuccess = { rel -> if (rel != null) UpdateUiState.Available(rel) else UpdateUiState.UpToDate },
                        onFailure = {
                            if (silentOnFailure) UpdateUiState.Idle
                            else UpdateUiState.Error(it.message ?: "Update check failed")
                        }
                    )
                )
            }
        }
    }

    fun downloadAndInstallUpdate(apkUrl: String) {
        val prevState = _uiState.value.updateUi
        _uiState.update { it.copy(updateUi = UpdateUiState.Downloading(0f)) }
        appScope.launch {
            val res = runCatching {
                AppUpdater.downloadAndPromptInstall(applicationContext, apkUrl) { pct ->
                    _uiState.update { it.copy(updateUi = UpdateUiState.Downloading(pct)) }
                }
            }
            _uiState.update { st ->
                st.copy(
                    updateUi = res.fold(
                        onSuccess = { UpdateUiState.Idle },
                        onFailure = { err ->
                            val msg = err.message ?: "APK update failed"
                            if (msg.contains("Install unknown apps") && prevState is UpdateUiState.Available) {
                                showErrorBanner(msg)
                                prevState
                            } else {
                                UpdateUiState.Error(msg)
                            }
                        }
                    )
                )
            }
        }
    }

    fun dismissPinPrompt() {
        _uiState.update { it.copy(pinPrompt = null) }
    }

    fun clearBanner() {
        _uiState.update { it.copy(statusBanner = null, statusIsError = false) }
    }

    fun showSuccessBanner(msg: String) {
        _uiState.update { it.copy(statusBanner = msg, statusIsError = false) }
    }

    fun showErrorBanner(msg: String) {
        _uiState.update { it.copy(statusBanner = msg, statusIsError = true) }
    }

    private fun handleCoreEvent(event: FfiEngineEvent) {
        if (event is FfiEngineEvent.TransferProgress) {
            val now = System.currentTimeMillis()
            if (now - lastAlertProgressMs >= 300L) {
                lastAlertProgressMs = now
                _alerts.tryEmit(event)
            }
        } else {
            _alerts.tryEmit(event)
        }
        when (event) {
            is FfiEngineEvent.PeerDiscovered,
            is FfiEngineEvent.PeerLost -> refreshStateFromEngineAsync()

            is FfiEngineEvent.PairingPinDisplay -> {
                _uiState.update {
                    it.copy(
                        isPairing = true,
                        pinPrompt = PinPromptUi(
                            sessionId = event.sessionId,
                            peerName = event.peerName,
                            displayPin = event.pin
                        )
                    )
                }
            }

            is FfiEngineEvent.PairingPinInputRequired -> {
                _uiState.update {
                    it.copy(
                        isPairing = false,
                        pinPrompt = PinPromptUi(
                            sessionId = event.sessionId,
                            peerName = event.peerName,
                            displayPin = null,
                            errorHint = event.errorHint
                        )
                    )
                }
            }

            is FfiEngineEvent.PairingCompleted -> {
                _uiState.update {
                    it.copy(
                        isPairing = false,
                        pinPrompt = null,
                        statusBanner = "Paired with ${event.peerName}",
                        statusIsError = false
                    )
                }
                refreshStateFromEngineAsync()
            }

            is FfiEngineEvent.PairingFailed -> {
                _uiState.update {
                    it.copy(
                        isPairing = false,
                        pinPrompt = null,
                        statusBanner = "Pairing failed: ${event.reason}",
                        statusIsError = true
                    )
                }
            }

            is FfiEngineEvent.Unpaired -> {
                _uiState.update {
                    it.copy(
                        isPairing = false,
                        pinPrompt = null,
                        activeTransfer = null,
                        statusBanner = "Device unpaired.",
                        statusIsError = false
                    )
                }
                refreshStateFromEngineAsync()
            }

            is FfiEngineEvent.DestinationNotConfigured -> {
                _uiState.update {
                    it.copy(
                        statusBanner = "Pick a Save Folder in Settings first to accept incoming files.",
                        statusIsError = true
                    )
                }
            }

            is FfiEngineEvent.TransferStarted -> {
                if (lastTerminalTransferId == event.transferId) {
                    lastTerminalTransferId = null
                }
                _uiState.update {
                    it.copy(
                        activeTransfer = ActiveTransferUi(
                            transferId = event.transferId,
                            bytesDone = 0L,
                            totalBytes = event.totalBytes.toLong(),
                            speedMbps = 0.0,
                            outgoing = event.outgoing
                        )
                    )
                }
            }

            is FfiEngineEvent.TransferProgress -> {
                if (lastTerminalTransferId == event.transferId) {
                    return
                }
                _uiState.update { st ->
                    val prev = st.activeTransfer
                    val doneLong = event.bytesDone.toLong()
                    val monotonicDone = if (prev != null && prev.transferId == event.transferId) {
                        maxOf(prev.bytesDone, doneLong)
                    } else {
                        doneLong
                    }
                    st.copy(
                        activeTransfer = ActiveTransferUi(
                            transferId = event.transferId,
                            bytesDone = monotonicDone,
                            totalBytes = event.totalBytes.toLong(),
                            speedMbps = event.speedBps / (1024.0 * 1024.0),
                            outgoing = event.outgoing
                        )
                    )
                }
            }

            is FfiEngineEvent.FileCommitted -> {
                refreshStateFromEngineAsync()
            }

            is FfiEngineEvent.TransferCompleted -> {
                lastTerminalTransferId = event.transferId
                _uiState.update {
                    it.copy(
                        activeTransfer = null,
                        statusBanner = if (event.outgoing) "Sent successfully." else "Received successfully.",
                        statusIsError = false
                    )
                }
                refreshStateFromEngineAsync()
            }

            is FfiEngineEvent.TransferCancelled -> {
                lastTerminalTransferId = event.transferId
                _uiState.update {
                    it.copy(
                        activeTransfer = null,
                        statusBanner = "Transfer cancelled.",
                        statusIsError = false
                    )
                }
                refreshStateFromEngineAsync()
            }

            is FfiEngineEvent.TransferError -> {
                _uiState.update {
                    it.copy(
                        activeTransfer = null,
                        statusBanner = "Transfer error: ${event.message}",
                        statusIsError = true
                    )
                }
            }
        }
    }

    companion object {
        private const val KEY_THEME = "ui_theme"
        private const val KEY_LAST_SEEN_VERSION = "last_seen_version"
        private const val KEY_LISTENER_WANTED = "listener_wanted"

        fun defaultWhatsNewNotes(): String =
            """
            What's New in LinkJet v${BuildConfig.VERSION_NAME}

            New Features:
            • Redesigned 3-tab cockpit UI (Transfer, History, Settings)
            • 5 live color themes including Daylight Crisp light mode
            • Clear Transfer History button & improved Save Folder controls
            • Automatic What's New popup after app updates
            • Adaptive lightning launcher icon & Publisher: Sumit Solanki

            Fixes & Improvements:
            • Incoming pairing PIN now wakes/alerts cleanly on lock screen & auto-clears
            • Fixed Unpair Device clearing active sessions, transfers, and shortcuts
            • Fixed Direct Share cold-start discovery & non-seekable file streams
            • Enabled Wi-Fi MulticastLock for reliable screen-off discovery
            • Android 15 foreground service timeout compliance
            """.trimIndent()
    }
}
