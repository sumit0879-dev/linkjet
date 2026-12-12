package com.linkjet.app

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.CreateNewFolder
import androidx.compose.material.icons.rounded.FolderOpen
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.SystemUpdate
import androidx.compose.material.icons.rounded.UploadFile
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import com.linkjet.app.service.LinkJetForegroundService
import com.linkjet.app.update.AppUpdater
import com.linkjet.app.update.ReleaseUpdate
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.linkjet_core.FfiTransferRecord

private val BgDark = Color(0xFF0A0E1C)
private val CardDark = Color(0xFF121930)
private val CardBorder = Color(0xFF2C3A66)
private val CyanAccent = Color(0xFF00E5FF)
private val VioletAccent = Color(0xFF8A4FFF)
private val EmeraldAccent = Color(0xFF00E676)
private val CoralAccent = Color(0xFFFF526C)
private val AmberAccent = Color(0xFFFFB340)
private val MutedText = Color(0xFF9AA8CC)

private val LinkJetColorScheme = darkColorScheme(
    primary = CyanAccent,
    secondary = VioletAccent,
    background = BgDark,
    surface = CardDark,
    onPrimary = Color(0xFF0A0E1C),
    onBackground = Color.White,
    onSurface = Color.White
)

private sealed interface UpdateUiState {
    data object Idle : UpdateUiState
    data object Checking : UpdateUiState
    data object UpToDate : UpdateUiState
    data class Available(val release: ReleaseUpdate) : UpdateUiState
    data class Downloading(val progress: Float) : UpdateUiState
    data class Error(val message: String) : UpdateUiState
}

class MainActivity : ComponentActivity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val app = application as LinkJetApp
        LinkJetForegroundService.start(this)

        setContent {
            MaterialTheme(colorScheme = LinkJetColorScheme) {
                LinkJetDashboard(app)
            }
        }
    }
}

@Composable
private fun LinkJetDashboard(app: LinkJetApp) {
    val state by app.uiState.collectAsState()
    val scope = rememberCoroutineScope()
    var updateUi by remember { mutableStateOf<UpdateUiState>(UpdateUiState.Idle) }

    val notifPermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { }

    val saveFolderPicker = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocumentTree()
    ) { uri ->
        if (uri != null) {
            runCatching {
                app.storageBridge.setSaveTreeUri(uri)
                app.engine.setSaveDir(uri.toString())
                app.refreshStateFromEngine()
            }.onFailure { app.showErrorBanner("Folder error: ${it.message}") }
        }
    }

    val sendFilesPicker = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenMultipleDocuments()
    ) { uris ->
        if (uris.isNotEmpty()) {
            scope.launch(Dispatchers.IO) {
                runCatching {
                    val items = app.storageBridge.openOutgoingFdItems(uris)
                    if (items.isNotEmpty()) {
                        app.engine.sendFdItems(items)
                    }
                }.onFailure { err ->
                    withContext(Dispatchers.Main) {
                        app.showErrorBanner("Send files failed: ${err.message}")
                    }
                }
            }
        }
    }

    val sendFolderPicker = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocumentTree()
    ) { uri ->
        if (uri != null) {
            scope.launch(Dispatchers.IO) {
                runCatching {
                    val items = app.storageBridge.openOutgoingFolderTree(uri)
                    if (items.isEmpty()) {
                        throw IllegalStateException("Selected folder contains no files")
                    }
                    app.engine.sendFdItems(items)
                }.onFailure { err ->
                    withContext(Dispatchers.Main) {
                        app.showErrorBanner("Send folder failed: ${err.message}")
                    }
                }
            }
        }
    }

    LaunchedEffect(Unit) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(
                app,
                Manifest.permission.POST_NOTIFICATIONS
            ) == PackageManager.PERMISSION_GRANTED
            if (!granted) {
                notifPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
        }
        app.refreshStateFromEngine()

        // Background auto-check for latest GitHub release
        withContext(Dispatchers.IO) {
            runCatching { AppUpdater.checkLatestRelease() }.onSuccess { rel ->
                if (rel != null) {
                    updateUi = UpdateUiState.Available(rel)
                }
            }
        }
    }

    state.pinPrompt?.let { prompt ->
        PinDialog(
            prompt = prompt,
            onDismiss = { app.dismissPinPrompt() },
            onSubmit = { pin ->
                runCatching {
                    app.engine.submitPairPin(prompt.sessionId, pin)
                }.onFailure { app.showErrorBanner("Pairing error: ${it.message}") }
                app.dismissPinPrompt()
            }
        )
    }

    Scaffold(containerColor = BgDark) { padding ->
        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            // Animated Gradient Header + Radar Orb + Listener Switch
            item {
                AnimatedHeaderCard(
                    isListening = state.isListening,
                    isOnline = state.pairedPeer?.online == true,
                    isTransferring = state.activeTransfer != null,
                    onToggleListener = { enabled ->
                        if (enabled) LinkJetForegroundService.start(app)
                        else LinkJetForegroundService.stop(app)
                    }
                )
            }

            // Status Banner
            item {
                AnimatedVisibility(
                    visible = state.statusBanner != null,
                    enter = fadeIn(),
                    exit = fadeOut()
                ) {
                    state.statusBanner?.let { banner ->
                        val isErr = banner.contains("error", ignoreCase = true) ||
                            banner.contains("failed", ignoreCase = true) ||
                            banner.contains("Pick a Save", ignoreCase = true)
                        val accent = if (isErr) CoralAccent else EmeraldAccent
                        Card(
                            colors = CardDefaults.cardColors(containerColor = accent.copy(alpha = 0.14f)),
                            border = BorderStroke(1.dp, accent),
                            shape = RoundedCornerShape(14.dp),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 14.dp, vertical = 10.dp),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Text(banner, color = Color.White, modifier = Modifier.weight(1f), fontSize = 13.sp)
                                TextButton(onClick = { app.clearBanner() }) {
                                    Text("OK", color = accent, fontWeight = FontWeight.Bold)
                                }
                            }
                        }
                    }
                }
            }

            // Live Transfer Progress Card with Cancel Button
            state.activeTransfer?.let { tr ->
                item {
                    ActiveTransferCard(
                        transfer = tr,
                        onCancel = {
                            scope.launch(Dispatchers.IO) {
                                runCatching { app.engine.cancelTransfer() }
                            }
                        }
                    )
                }
            }

            // Paired Laptop Card
            item {
                StyledCard {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text("Paired Laptop", fontWeight = FontWeight.Bold, fontSize = 16.sp, color = Color.White)
                        TextButton(onClick = { runCatching { app.engine.triggerDiscovery() } }) {
                            Icon(Icons.Rounded.Refresh, contentDescription = null, tint = CyanAccent, modifier = Modifier.size(16.dp))
                            Spacer(Modifier.width(4.dp))
                            Text("Scan", color = CyanAccent)
                        }
                    }
                    Spacer(Modifier.height(6.dp))
                    val paired = state.pairedPeer
                    if (paired != null) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text(paired.deviceName, color = CyanAccent, fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
                            Spacer(Modifier.width(8.dp))
                            val pillColor = if (paired.online) EmeraldAccent else AmberAccent
                            Text(
                                text = if (paired.online) "● Online (${paired.ip})" else "○ Offline",
                                color = pillColor,
                                fontSize = 13.sp
                            )
                        }
                        Spacer(Modifier.height(10.dp))
                        OutlinedButton(
                            onClick = {
                                runCatching {
                                    app.engine.unpair()
                                    app.refreshStateFromEngine()
                                }.onFailure { app.showErrorBanner("Unpair error: ${it.message}") }
                            },
                            border = BorderStroke(1.dp, CoralAccent),
                            shape = RoundedCornerShape(10.dp)
                        ) {
                            Text("Unpair Laptop", color = CoralAccent)
                        }
                    } else {
                        val candidate = state.discoveredPeers.firstOrNull()
                        if (candidate != null) {
                            Text("Found on LAN: ${candidate.deviceName} (${candidate.ip})", color = CyanAccent, fontSize = 14.sp)
                            Spacer(Modifier.height(10.dp))
                            Button(
                                onClick = {
                                    runCatching { app.engine.startPairing(candidate.deviceId) }
                                        .onFailure { app.showErrorBanner("Pairing error: ${it.message}") }
                                },
                                colors = ButtonDefaults.buttonColors(containerColor = VioletAccent),
                                shape = RoundedCornerShape(12.dp)
                            ) {
                                Text("Pair with 4-Digit PIN", color = Color.White, fontWeight = FontWeight.Bold)
                            }
                        } else {
                            Text(
                                "Connect Phone or Laptop Hotspot and open LinkJet on Windows.",
                                color = MutedText,
                                fontSize = 13.sp
                            )
                        }
                    }
                }
            }

            // In-App Quick Send Card (Files & Full Folders)
            item {
                StyledCard {
                    Text("Quick Share to Laptop", fontWeight = FontWeight.Bold, fontSize = 16.sp, color = Color.White)
                    Spacer(Modifier.height(4.dp))
                    Text(
                        "Send files or entire folders right here, or use Share Sheet from any app.",
                        color = MutedText,
                        fontSize = 12.5.sp
                    )
                    Spacer(Modifier.height(12.dp))
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        Button(
                            onClick = { sendFilesPicker.launch(arrayOf("*/*")) },
                            enabled = state.pairedPeer != null,
                            colors = ButtonDefaults.buttonColors(containerColor = CyanAccent),
                            shape = RoundedCornerShape(12.dp),
                            modifier = Modifier.weight(1f)
                        ) {
                            Icon(Icons.Rounded.UploadFile, contentDescription = null, tint = BgDark, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text("Send Files", color = BgDark, fontWeight = FontWeight.Bold)
                        }
                        Button(
                            onClick = { sendFolderPicker.launch(null) },
                            enabled = state.pairedPeer != null,
                            colors = ButtonDefaults.buttonColors(containerColor = VioletAccent),
                            shape = RoundedCornerShape(12.dp),
                            modifier = Modifier.weight(1f)
                        ) {
                            Icon(Icons.Rounded.CreateNewFolder, contentDescription = null, tint = Color.White, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text("Send Folder", color = Color.White, fontWeight = FontWeight.Bold)
                        }
                    }
                }
            }

            // Save Location & Subfolder Toggle
            item {
                StyledCard {
                    Text("Save Location", fontWeight = FontWeight.Bold, fontSize = 16.sp, color = Color.White)
                    Spacer(Modifier.height(6.dp))
                    Text(
                        text = state.saveFolderLabel ?: "Not selected yet (required to receive files)",
                        color = if (state.saveFolderLabel != null) CyanAccent else AmberAccent,
                        fontSize = 13.5.sp
                    )
                    Spacer(Modifier.height(10.dp))
                    Button(
                        onClick = { saveFolderPicker.launch(null) },
                        colors = ButtonDefaults.buttonColors(containerColor = Color(0xFF23325E)),
                        shape = RoundedCornerShape(12.dp)
                    ) {
                        Icon(Icons.Rounded.FolderOpen, contentDescription = null, tint = CyanAccent, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(6.dp))
                        Text(
                            if (state.saveFolderLabel == null) "Select Save Folder" else "Change Folder",
                            color = Color.White
                        )
                    }
                    Spacer(Modifier.height(10.dp))
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text("Save inside \"LinkJet\" subfolder", color = Color.White, fontSize = 14.sp)
                        Switch(
                            checked = state.useSubfolder,
                            onCheckedChange = { enabled ->
                                runCatching {
                                    app.engine.setUseSubfolder(enabled)
                                    app.refreshStateFromEngine()
                                }.onFailure { app.showErrorBanner("Settings error: ${it.message}") }
                            },
                            colors = SwitchDefaults.colors(checkedThumbColor = BgDark, checkedTrackColor = CyanAccent)
                        )
                    }
                }
            }

            // In-App GitHub Release Updater Card
            item {
                UpdateCard(
                    updateUi = updateUi,
                    onCheck = {
                        updateUi = UpdateUiState.Checking
                        scope.launch(Dispatchers.IO) {
                            val res = runCatching { AppUpdater.checkLatestRelease() }
                            withContext(Dispatchers.Main) {
                                updateUi = res.fold(
                                    onSuccess = { rel -> if (rel != null) UpdateUiState.Available(rel) else UpdateUiState.UpToDate },
                                    onFailure = { err -> UpdateUiState.Error(err.message ?: "Update check failed") }
                                )
                            }
                        }
                    },
                    onInstall = { url ->
                        updateUi = UpdateUiState.Downloading(0f)
                        scope.launch(Dispatchers.IO) {
                            runCatching {
                                AppUpdater.downloadAndPromptInstall(app, url) { p ->
                                    scope.launch(Dispatchers.Main) {
                                        updateUi = UpdateUiState.Downloading(p)
                                    }
                                }
                            }.onFailure { err ->
                                withContext(Dispatchers.Main) {
                                    updateUi = UpdateUiState.Error(err.message ?: "Download failed")
                                }
                            }
                        }
                    }
                )
            }

            // Recent Transfers
            item {
                Text("Recent Transfers", fontWeight = FontWeight.Bold, fontSize = 16.sp, color = Color.White)
            }
            if (state.recentTransfers.isEmpty()) {
                item {
                    Text(
                        "No transfers yet. Send files or folders above, or use Android Share Sheet.",
                        color = MutedText,
                        fontSize = 13.sp
                    )
                }
            } else {
                items(state.recentTransfers) { rec ->
                    RecentTransferRow(rec)
                }
            }
        }
    }
}

@Composable
private fun StyledCard(content: @Composable () -> Unit) {
    Card(
        colors = CardDefaults.cardColors(containerColor = CardDark),
        border = BorderStroke(1.dp, CardBorder),
        shape = RoundedCornerShape(16.dp),
        modifier = Modifier.fillMaxWidth()
    ) {
        Column(modifier = Modifier.padding(16.dp)) {
            content()
        }
    }
}

@Composable
private fun AnimatedHeaderCard(
    isListening: Boolean,
    isOnline: Boolean,
    isTransferring: Boolean,
    onToggleListener: (Boolean) -> Unit
) {
    val infinite = rememberInfiniteTransition(label = "radar")
    val pulse by infinite.animateFloat(
        initialValue = 0f,
        targetValue = 1f,
        animationSpec = infiniteRepeatable(
            animation = tween(1800, easing = LinearEasing),
            repeatMode = RepeatMode.Restart
        ),
        label = "pulse"
    )
    val orbColor = when {
        isTransferring -> VioletAccent
        isOnline -> EmeraldAccent
        isListening -> CyanAccent
        else -> AmberAccent
    }

    Box(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(18.dp))
            .background(
                Brush.linearGradient(
                    listOf(Color(0xFF15224A), Color(0xFF1F1B4D))
                )
            )
            .padding(16.dp)
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Canvas(modifier = Modifier.size(44.dp)) {
                    val center = Offset(size.width / 2f, size.height / 2f)
                    if (isListening) {
                        for (ring in 0..1) {
                            val phase = (pulse + ring * 0.5f) % 1f
                            val radius = 10f + phase * 26f
                            val alpha = (1f - phase) * 0.65f
                            drawCircle(
                                color = orbColor.copy(alpha = alpha),
                                radius = radius,
                                center = center,
                                style = Stroke(width = 3f)
                            )
                        }
                    }
                    drawCircle(color = orbColor, radius = 11f, center = center)
                }
                Spacer(Modifier.width(12.dp))
                Column {
                    Text("LinkJet", fontSize = 22.sp, fontWeight = FontWeight.ExtraBold, color = Color.White)
                    Text(
                        text = when {
                            isTransferring -> "Parallel LAN Transfer Active"
                            isOnline -> "Connected on Local Wi-Fi"
                            isListening -> "Always-Ready LAN Listener"
                            else -> "Listener Paused"
                        },
                        fontSize = 12.sp,
                        color = MutedText
                    )
                }
            }
            Switch(
                checked = isListening,
                onCheckedChange = onToggleListener,
                colors = SwitchDefaults.colors(checkedThumbColor = BgDark, checkedTrackColor = CyanAccent)
            )
        }
    }
}

@Composable
private fun ActiveTransferCard(
    transfer: ActiveTransferUi,
    onCancel: () -> Unit
) {
    val rawPct = if (transfer.totalBytes > 0) {
        (transfer.bytesDone.toFloat() / transfer.totalBytes.toFloat()).coerceIn(0f, 1f)
    } else 0f
    val animPct by animateFloatAsState(targetValue = rawPct, animationSpec = tween(200), label = "pct")
    val dirLabel = if (transfer.outgoing) "Sending" else "Receiving"

    Card(
        colors = CardDefaults.cardColors(containerColor = Color(0xFF1A224A)),
        border = BorderStroke(1.5.dp, VioletAccent),
        shape = RoundedCornerShape(16.dp),
        modifier = Modifier.fillMaxWidth()
    ) {
        Column(modifier = Modifier.padding(16.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Column {
                    Text(
                        "$dirLabel • ${String.format("%.1f", transfer.speedMbps)} MB/s",
                        color = CyanAccent,
                        fontWeight = FontWeight.Bold,
                        fontSize = 15.sp
                    )
                    Text(
                        "${formatBytes(transfer.bytesDone)} / ${formatBytes(transfer.totalBytes)}",
                        color = MutedText,
                        fontSize = 12.sp
                    )
                }
                Button(
                    onClick = onCancel,
                    colors = ButtonDefaults.buttonColors(containerColor = CoralAccent),
                    shape = RoundedCornerShape(10.dp)
                ) {
                    Icon(Icons.Rounded.Close, contentDescription = null, tint = Color.White, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(4.dp))
                    Text("Cancel", color = Color.White, fontWeight = FontWeight.Bold)
                }
            }
            Spacer(Modifier.height(10.dp))
            LinearProgressIndicator(
                progress = { animPct },
                color = CyanAccent,
                trackColor = BgDark,
                modifier = Modifier
                    .fillMaxWidth()
                    .height(10.dp)
                    .clip(RoundedCornerShape(5.dp))
            )
        }
    }
}

@Composable
private fun UpdateCard(
    updateUi: UpdateUiState,
    onCheck: () -> Unit,
    onInstall: (String) -> Unit
) {
    StyledCard {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically
        ) {
            Text(
                "App Updates • v${BuildConfig.VERSION_NAME}",
                fontWeight = FontWeight.Bold,
                fontSize = 15.sp,
                color = Color.White
            )
            if (updateUi !is UpdateUiState.Checking && updateUi !is UpdateUiState.Downloading) {
                TextButton(onClick = onCheck) {
                    Text("Check", color = CyanAccent)
                }
            }
        }

        when (updateUi) {
            UpdateUiState.Idle -> {}
            UpdateUiState.Checking -> {
                Text("Checking GitHub Releases...", color = CyanAccent, fontSize = 13.sp)
            }
            UpdateUiState.UpToDate -> {
                Text("You are on the latest release.", color = EmeraldAccent, fontSize = 13.sp)
            }
            is UpdateUiState.Error -> {
                Text(updateUi.message, color = CoralAccent, fontSize = 12.5.sp)
            }
            is UpdateUiState.Downloading -> {
                Text("Downloading APK (${(updateUi.progress * 100).toInt()}%)...", color = CyanAccent, fontSize = 13.sp)
                Spacer(Modifier.height(6.dp))
                LinearProgressIndicator(
                    progress = { updateUi.progress },
                    color = EmeraldAccent,
                    trackColor = BgDark,
                    modifier = Modifier.fillMaxWidth().height(8.dp).clip(RoundedCornerShape(4.dp))
                )
            }
            is UpdateUiState.Available -> {
                Spacer(Modifier.height(6.dp))
                Text(
                    "Update Ready: ${updateUi.release.tagName}",
                    color = EmeraldAccent,
                    fontWeight = FontWeight.Bold,
                    fontSize = 14.sp
                )
                Spacer(Modifier.height(6.dp))
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(10.dp))
                        .background(BgDark)
                        .padding(10.dp)
                ) {
                    Text(updateUi.release.changelog, color = MutedText, fontSize = 12.5.sp)
                }
                Spacer(Modifier.height(10.dp))
                Button(
                    onClick = { onInstall(updateUi.release.apkUrl) },
                    colors = ButtonDefaults.buttonColors(containerColor = EmeraldAccent),
                    shape = RoundedCornerShape(12.dp)
                ) {
                    Icon(Icons.Rounded.SystemUpdate, contentDescription = null, tint = BgDark, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Download & Update APK", color = BgDark, fontWeight = FontWeight.Bold)
                }
            }
        }
    }
}

@Composable
private fun RecentTransferRow(rec: FfiTransferRecord) {
    Card(
        colors = CardDefaults.cardColors(containerColor = CardDark),
        border = BorderStroke(1.dp, CardBorder),
        shape = RoundedCornerShape(14.dp),
        modifier = Modifier.fillMaxWidth()
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(12.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.weight(1f)) {
                Icon(
                    imageVector = if (rec.outgoing) Icons.Rounded.ArrowUpward else Icons.Rounded.ArrowDownward,
                    contentDescription = null,
                    tint = if (rec.outgoing) CyanAccent else EmeraldAccent,
                    modifier = Modifier.size(20.dp)
                )
                Spacer(Modifier.width(10.dp))
                Column {
                    Text(rec.file_nameCompat(), fontWeight = FontWeight.Medium, color = Color.White, fontSize = 14.sp)
                    rec.destinationPath?.let { path ->
                        Text(path, color = MutedText, fontSize = 11.5.sp)
                    }
                }
            }
            Text(
                text = formatBytes(rec.totalBytes.toLong()),
                color = CyanAccent,
                fontSize = 12.5.sp
            )
        }
    }
}

private fun FfiTransferRecord.file_nameCompat(): String = fileName

@Composable
private fun PinDialog(
    prompt: PinPromptUi,
    onDismiss: () -> Unit,
    onSubmit: (String) -> Unit
) {
    var pinInput by remember { mutableStateOf("") }
    AlertDialog(
        containerColor = CardDark,
        titleContentColor = Color.White,
        textContentColor = Color.White,
        onDismissRequest = onDismiss,
        title = { Text("Pair with ${prompt.peerName}", fontWeight = FontWeight.Bold) },
        text = {
            if (prompt.displayPin != null) {
                Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.fillMaxWidth()) {
                    Text("Enter this 4-digit PIN on ${prompt.peerName}:", color = MutedText)
                    Spacer(Modifier.height(12.dp))
                    Text(
                        prompt.displayPin,
                        fontSize = 36.sp,
                        fontWeight = FontWeight.ExtraBold,
                        color = CyanAccent
                    )
                }
            } else {
                Column {
                    Text("Enter the 4-digit PIN shown on ${prompt.peerName}:", color = MutedText)
                    Spacer(Modifier.height(10.dp))
                    OutlinedTextField(
                        value = pinInput,
                        onValueChange = { if (it.length <= 4 && it.all(Char::isDigit)) pinInput = it },
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        singleLine = true,
                        label = { Text("4-digit PIN") }
                    )
                }
            }
        },
        confirmButton = {
            if (prompt.displayPin != null) {
                Button(
                    onClick = onDismiss,
                    colors = ButtonDefaults.buttonColors(containerColor = VioletAccent)
                ) { Text("OK", color = Color.White) }
            } else {
                Button(
                    enabled = pinInput.length == 4,
                    onClick = { onSubmit(pinInput) },
                    colors = ButtonDefaults.buttonColors(containerColor = CyanAccent)
                ) { Text("Pair", color = BgDark, fontWeight = FontWeight.Bold) }
            }
        },
        dismissButton = {
            if (prompt.displayPin == null) {
                TextButton(onClick = onDismiss) { Text("Cancel", color = MutedText) }
            }
        }
    )
}

private fun formatBytes(bytes: Long): String {
    if (bytes <= 0) return ""
    val kb = bytes / 1024.0
    if (kb < 1024) return String.format("%.1f KB", kb)
    val mb = kb / 1024.0
    if (mb < 1024) return String.format("%.1f MB", mb)
    return String.format("%.2f GB", mb / 1024.0)
}
