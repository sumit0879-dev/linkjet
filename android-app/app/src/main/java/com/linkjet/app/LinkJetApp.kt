package com.linkjet.app

import android.app.Application
import android.net.Network
import android.os.Build
import android.os.ParcelFileDescriptor
import com.linkjet.app.share.DirectShareManager
import com.linkjet.app.storage.AndroidStorageBridge
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import uniffi.linkjet_core.AndroidBridge
import uniffi.linkjet_core.EngineEventListener
import uniffi.linkjet_core.FfiEngineEvent
import uniffi.linkjet_core.FfiPeerInfo
import uniffi.linkjet_core.FfiTransferRecord
import uniffi.linkjet_core.LinkJetEngineHandle
import java.io.File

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
    val displayPin: String? // non-null if showing PIN, null if user must enter PIN
)

data class LinkJetUiState(
    val isListening: Boolean = false,
    val pairedPeer: FfiPeerInfo? = null,
    val discoveredPeers: List<FfiPeerInfo> = emptyList(),
    val saveFolderLabel: String? = null,
    val useSubfolder: Boolean = false,
    val activeTransfer: ActiveTransferUi? = null,
    val recentTransfers: List<FfiTransferRecord> = emptyList(),
    val pinPrompt: PinPromptUi? = null,
    val statusBanner: String? = null
)

class LinkJetApp : Application() {

    lateinit var storageBridge: AndroidStorageBridge
        private set

    lateinit var engine: LinkJetEngineHandle
        private set

    private val _uiState = MutableStateFlow(LinkJetUiState())
    val uiState: StateFlow<LinkJetUiState> = _uiState.asStateFlow()

    private val _alerts = MutableSharedFlow<FfiEngineEvent>(extraBufferCapacity = 32)
    val alerts = _alerts.asSharedFlow()

    @Volatile
    private var activeWifiNetwork: Network? = null

    @Volatile
    private var lanProbeIps: List<String> = emptyList()

    override fun onCreate() {
        super.onCreate()
        storageBridge = AndroidStorageBridge(this)

        val dataDir = File(filesDir, "linkjet_core").apply { mkdirs() }.absolutePath
        val deviceName = "${Build.MANUFACTURER} ${Build.MODEL}".trim()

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
        refreshStateFromEngine()
    }

    fun updateWifiNetwork(network: Network?, probeIps: List<String>) {
        activeWifiNetwork = network
        lanProbeIps = probeIps
        if (_uiState.value.isListening) {
            engine.triggerDiscovery()
        }
    }

    fun setListeningState(listening: Boolean) {
        _uiState.update { it.copy(isListening = listening) }
        refreshStateFromEngine()
    }

    fun refreshStateFromEngine() {
        val settings = engine.getSettings()
        val paired = engine.getPairedPeer()
        val discovered = engine.getDiscoveredPeers()
        val recent = engine.getRecentTransfers()
        if (paired != null) {
            DirectShareManager.publishPairedLaptop(this, paired.deviceName)
        } else {
            DirectShareManager.clearShortcuts(this)
        }
        _uiState.update {
            it.copy(
                pairedPeer = paired,
                discoveredPeers = discovered,
                saveFolderLabel = storageBridge.getSaveFolderLabel(),
                useSubfolder = settings.useLinkjetSubfolder,
                recentTransfers = recent
            )
        }
    }

    fun dismissPinPrompt() {
        _uiState.update { it.copy(pinPrompt = null) }
    }

    fun clearBanner() {
        _uiState.update { it.copy(statusBanner = null) }
    }

    fun showErrorBanner(msg: String) {
        _uiState.update { it.copy(statusBanner = msg) }
    }

    private fun handleCoreEvent(event: FfiEngineEvent) {
        _alerts.tryEmit(event)
        when (event) {
            is FfiEngineEvent.PeerDiscovered,
            is FfiEngineEvent.PeerLost -> refreshStateFromEngine()

            is FfiEngineEvent.PairingPinDisplay -> {
                _uiState.update {
                    it.copy(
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
                        pinPrompt = PinPromptUi(
                            sessionId = event.sessionId,
                            peerName = event.peerName,
                            displayPin = null
                        )
                    )
                }
            }

            is FfiEngineEvent.PairingCompleted -> {
                _uiState.update {
                    it.copy(
                        pinPrompt = null,
                        statusBanner = "Paired with ${event.peerName}"
                    )
                }
                refreshStateFromEngine()
            }

            is FfiEngineEvent.PairingFailed -> {
                _uiState.update {
                    it.copy(
                        pinPrompt = null,
                        statusBanner = "Pairing failed: ${event.reason}"
                    )
                }
            }

            is FfiEngineEvent.DestinationNotConfigured -> {
                _uiState.update {
                    it.copy(statusBanner = "Pick a Save Folder first to accept incoming files.")
                }
            }

            is FfiEngineEvent.TransferStarted -> {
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
                _uiState.update {
                    it.copy(
                        activeTransfer = ActiveTransferUi(
                            transferId = event.transferId,
                            bytesDone = event.bytesDone.toLong(),
                            totalBytes = event.totalBytes.toLong(),
                            speedMbps = event.speedBps / (1024.0 * 1024.0),
                            outgoing = event.outgoing
                        )
                    )
                }
            }

            is FfiEngineEvent.FileCommitted -> {
                refreshStateFromEngine()
            }

            is FfiEngineEvent.TransferCompleted -> {
                _uiState.update {
                    it.copy(
                        activeTransfer = null,
                        statusBanner = if (event.outgoing) "Sent successfully" else "Received successfully"
                    )
                }
                refreshStateFromEngine()
            }

            is FfiEngineEvent.TransferCancelled -> {
                _uiState.update {
                    it.copy(
                        activeTransfer = null,
                        statusBanner = "Transfer cancelled."
                    )
                }
                refreshStateFromEngine()
            }

            is FfiEngineEvent.TransferError -> {
                _uiState.update {
                    it.copy(
                        activeTransfer = null,
                        statusBanner = "Transfer error: ${event.message}"
                    )
                }
            }

            else -> {}
        }
    }
}
