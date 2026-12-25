package com.linkjet.app

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color as AndroidColor
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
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
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.displayCutoutPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.CreateNewFolder
import androidx.compose.material.icons.rounded.DeleteSweep
import androidx.compose.material.icons.rounded.FolderOpen
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.SwapHoriz
import androidx.compose.material.icons.rounded.SystemUpdate
import androidx.compose.material.icons.rounded.UploadFile
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import com.linkjet.app.service.LinkJetForegroundService
import uniffi.linkjet_core.FfiTransferRecord
import java.util.Locale

private enum class DashboardTab(val label: String, val icon: ImageVector) {
    TRANSFER("Transfer", Icons.Rounded.SwapHoriz),
    HISTORY("History", Icons.Rounded.History),
    SETTINGS("Settings", Icons.Rounded.Settings)
}

private data class AppPalette(
    val bg: Color,
    val surface: Color,
    val surfaceAlt: Color,
    val border: Color,
    val accent: Color,
    val accentSecondary: Color,
    val textPrimary: Color,
    val textMuted: Color,
    val success: Color,
    val danger: Color,
    val dangerBg: Color,
    val warning: Color,
    val accentText: Color,
    val isLight: Boolean
)

private fun paletteFor(themeId: ThemeId): AppPalette = when (themeId) {
    ThemeId.MIDNIGHT_JET -> AppPalette(
        bg = Color(0xFF090D16),
        surface = Color(0xFF111827),
        surfaceAlt = Color(0xFF182238),
        border = Color(0xFF263452),
        accent = Color(0xFF38BDF8),
        accentSecondary = Color(0xFF818CF8),
        textPrimary = Color(0xFFF8FAFC),
        textMuted = Color(0xFF94A3B8),
        success = Color(0xFF34D399),
        danger = Color(0xFFFB7185),
        dangerBg = Color(0xFFBE185D),
        warning = Color(0xFFFBBF24),
        accentText = Color(0xFF090D16),
        isLight = false
    )

    ThemeId.SOLAR_AMBER -> AppPalette(
        bg = Color(0xFF0D0B0A),
        surface = Color(0xFF181411),
        surfaceAlt = Color(0xFF221C18),
        border = Color(0xFF3C3028),
        accent = Color(0xFFF59E0B),
        accentSecondary = Color(0xFFFB923C),
        textPrimary = Color(0xFFFAF7F2),
        textMuted = Color(0xFFA8A29E),
        success = Color(0xFF4ADE80),
        danger = Color(0xFFF43F5E),
        dangerBg = Color(0xFFBE123C),
        warning = Color(0xFFFACC15),
        accentText = Color(0xFF100C08),
        isLight = false
    )

    ThemeId.EMERALD_PULSE -> AppPalette(
        bg = Color(0xFF07110E),
        surface = Color(0xFF0D1E19),
        surfaceAlt = Color(0xFF122A23),
        border = Color(0xFF1E4237),
        accent = Color(0xFF10B981),
        accentSecondary = Color(0xFF2DD4BF),
        textPrimary = Color(0xFFF0FDF8),
        textMuted = Color(0xFF94B8AC),
        success = Color(0xFF34D399),
        danger = Color(0xFFFB7185),
        dangerBg = Color(0xFFBE123C),
        warning = Color(0xFFFBBF24),
        accentText = Color(0xFF07110E),
        isLight = false
    )

    ThemeId.CRIMSON_VELOCITY -> AppPalette(
        bg = Color(0xFF0F090D),
        surface = Color(0xFF1B1017),
        surfaceAlt = Color(0xFF271621),
        border = Color(0xFF452639),
        accent = Color(0xFFF43F5E),
        accentSecondary = Color(0xFFFB7185),
        textPrimary = Color(0xFFFDF2F5),
        textMuted = Color(0xFFBA9CA8),
        success = Color(0xFF34D399),
        danger = Color(0xFFEF4444),
        dangerBg = Color(0xFFB91C1C),
        warning = Color(0xFFFBBF24),
        accentText = Color.White,
        isLight = false
    )

    ThemeId.DAYLIGHT_CRISP -> AppPalette(
        bg = Color(0xFFF3F6FB),
        surface = Color(0xFFFFFFFF),
        surfaceAlt = Color(0xFFEDF2FA),
        border = Color(0xFFD6DEEB),
        accent = Color(0xFF2563EB),
        accentSecondary = Color(0xFF4F46E5),
        textPrimary = Color(0xFF0F172A),
        textMuted = Color(0xFF64748B),
        success = Color(0xFF10B981),
        danger = Color(0xFFE11D48),
        dangerBg = Color(0xFFBE123C),
        warning = Color(0xFFD97706),
        accentText = Color.White,
        isLight = true
    )
}

class MainActivity : ComponentActivity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val app = application as LinkJetApp
        if (savedInstanceState == null && app.uiState.value.listenerWantedByUser) {
            LinkJetForegroundService.start(this)
        }

        setContent {
            val state by app.uiState.collectAsState()
            val palette = paletteFor(state.themeId)

            LaunchedEffect(palette.isLight) {
                if (palette.isLight) {
                    enableEdgeToEdge(
                        statusBarStyle = SystemBarStyle.light(
                            AndroidColor.TRANSPARENT,
                            AndroidColor.TRANSPARENT
                        ),
                        navigationBarStyle = SystemBarStyle.light(
                            AndroidColor.TRANSPARENT,
                            AndroidColor.TRANSPARENT
                        )
                    )
                } else {
                    enableEdgeToEdge(
                        statusBarStyle = SystemBarStyle.dark(AndroidColor.TRANSPARENT),
                        navigationBarStyle = SystemBarStyle.dark(AndroidColor.TRANSPARENT)
                    )
                }
            }

            val scheme = if (palette.isLight) {
                lightColorScheme(
                    primary = palette.accent,
                    secondary = palette.accentSecondary,
                    background = palette.bg,
                    surface = palette.surface,
                    onPrimary = palette.accentText,
                    onBackground = palette.textPrimary,
                    onSurface = palette.textPrimary
                )
            } else {
                darkColorScheme(
                    primary = palette.accent,
                    secondary = palette.accentSecondary,
                    background = palette.bg,
                    surface = palette.surface,
                    onPrimary = palette.accentText,
                    onBackground = palette.textPrimary,
                    onSurface = palette.textPrimary
                )
            }

            MaterialTheme(colorScheme = scheme) {
                LinkJetDashboard(app, state, palette)
            }
        }
    }
}

@Composable
private fun LinkJetDashboard(
    app: LinkJetApp,
    state: LinkJetUiState,
    p: AppPalette
) {
    val context = LocalContext.current
    var activeTabName by rememberSaveable { mutableStateOf(DashboardTab.TRANSFER.name) }
    val activeTab = DashboardTab.entries.firstOrNull { it.name == activeTabName } ?: DashboardTab.TRANSFER
    var confirmUnpair by rememberSaveable { mutableStateOf(false) }
    var confirmClearHistory by rememberSaveable { mutableStateOf(false) }
    var notifDenied by rememberSaveable { mutableStateOf(false) }

    val notifPermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { granted ->
        notifDenied = !granted
    }

    val saveFolderPicker = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocumentTree()
    ) { uri ->
        if (uri != null) {
            app.setSaveFolderUri(uri)
        }
    }

    val sendFilesPicker = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenMultipleDocuments()
    ) { uris ->
        if (uris.isNotEmpty()) {
            app.sendFiles(uris)
        }
    }

    val sendFolderPicker = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocumentTree()
    ) { uri ->
        if (uri != null) {
            app.sendFolder(uri)
        }
    }

    LaunchedEffect(Unit) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val granted = ContextCompat.checkSelfPermission(
                app,
                Manifest.permission.POST_NOTIFICATIONS
            ) == PackageManager.PERMISSION_GRANTED
            notifDenied = !granted
            if (!granted) {
                notifPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
        }
        app.refreshStateFromEngineAsync()
        app.checkUpdatesIfNotChecked()
    }

    // Overlays
    state.pinPrompt?.let { prompt ->
        PinDialog(
            p = p,
            prompt = prompt,
            onDismiss = {
                if (prompt.displayPin != null) {
                    app.dismissPinPrompt()
                } else {
                    app.cancelPairing(prompt.sessionId)
                }
            },
            onSubmit = { pin -> app.submitPin(prompt.sessionId, pin) }
        )
    }

    if (confirmUnpair) {
        val peerName = state.pairedPeer?.deviceName ?: "this device"
        AlertDialog(
            containerColor = p.surface,
            titleContentColor = p.textPrimary,
            textContentColor = p.textMuted,
            onDismissRequest = { confirmUnpair = false },
            title = { Text("Unpair from $peerName?", fontWeight = FontWeight.Bold) },
            text = {
                Text("Active transfers will stop, and a 4-digit PIN will be required to reconnect.")
            },
            confirmButton = {
                Button(
                    onClick = {
                        confirmUnpair = false
                        app.unpair()
                    },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = p.dangerBg,
                        contentColor = Color.White
                    )
                ) {
                    Text("Unpair now", fontWeight = FontWeight.Bold)
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmUnpair = false }) {
                    Text("Keep paired", color = p.textMuted)
                }
            }
        )
    }

    if (confirmClearHistory) {
        AlertDialog(
            containerColor = p.surface,
            titleContentColor = p.textPrimary,
            textContentColor = p.textMuted,
            onDismissRequest = { confirmClearHistory = false },
            title = { Text("Clear transfer history?", fontWeight = FontWeight.Bold) },
            text = {
                Text("This clears the recorded list inside LinkJet. Saved files on your device are not deleted.")
            },
            confirmButton = {
                Button(
                    onClick = {
                        confirmClearHistory = false
                        app.clearHistory()
                    },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = p.dangerBg,
                        contentColor = Color.White
                    )
                ) {
                    Text("Clear all", fontWeight = FontWeight.Bold)
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmClearHistory = false }) {
                    Text("Cancel", color = p.textMuted)
                }
            }
        )
    }

    if (state.showWhatsNew) {
        WhatsNewDialog(
            p = p,
            notes = state.whatsNewNotes,
            onDismiss = { app.dismissWhatsNew() }
        )
    }

    Scaffold(
        containerColor = p.bg,
        topBar = {
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .fillMaxWidth()
                    .statusBarsPadding()
                    .displayCutoutPadding()
                    .padding(horizontal = 16.dp, vertical = 10.dp)
            ) {
                Box(modifier = Modifier.fillMaxWidth().widthIn(max = 640.dp)) {
                    TopHeaderBar(
                        p = p,
                        isListening = state.isListening,
                        isOnline = state.pairedPeer?.online == true,
                        peerName = state.pairedPeer?.deviceName,
                        isTransferring = state.activeTransfer != null,
                        onToggleListener = { enabled ->
                            app.setUserWantedListener(enabled)
                            if (enabled) LinkJetForegroundService.start(app)
                            else LinkJetForegroundService.stop(app)
                        }
                    )
                }
            }
        },
        bottomBar = {
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .fillMaxWidth()
                    .background(p.surface)
            ) {
                BottomTabBar(
                    p = p,
                    activeTab = activeTab,
                    historyCount = state.recentTransfers.size,
                    hasUpdate = state.updateUi is UpdateUiState.Available,
                    onSelect = { activeTabName = it.name }
                )
            }
        }
    ) { padding ->
        Box(
            contentAlignment = Alignment.TopCenter,
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .displayCutoutPadding()
        ) {
            LazyColumn(
                modifier = Modifier
                    .fillMaxWidth()
                    .widthIn(max = 640.dp)
                    .padding(horizontal = 16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
                contentPadding = PaddingValues(top = 4.dp, bottom = 18.dp)
            ) {
                if (state.statusBanner != null) {
                    item(key = "status_banner") {
                        val banner = state.statusBanner
                        val tint = if (state.statusIsError) p.danger else p.success
                        Card(
                            colors = CardDefaults.cardColors(containerColor = tint.copy(alpha = 0.14f)),
                            border = BorderStroke(1.dp, tint),
                            shape = RoundedCornerShape(12.dp),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 14.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Text(
                                    banner,
                                    color = p.textPrimary,
                                    modifier = Modifier.weight(1f),
                                    fontSize = 13.sp
                                )
                                TextButton(onClick = { app.clearBanner() }) {
                                    Text("OK", color = tint, fontWeight = FontWeight.Bold)
                                }
                            }
                        }
                    }
                }

            when (activeTab) {
                DashboardTab.TRANSFER -> {
                    state.activeTransfer?.let { tr ->
                        item {
                            ActiveTransferCard(
                                p = p,
                                transfer = tr,
                                onCancel = { app.cancelActiveTransfer() }
                            )
                        }
                    }

                    // Connection Stage
                    item {
                        StyledCard(p) {
                            val peer = state.pairedPeer
                            if (peer != null) {
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    verticalAlignment = Alignment.CenterVertically
                                ) {
                                    Column(modifier = Modifier.weight(1f)) {
                                        Text("Paired Device", color = p.textMuted, fontSize = 12.sp)
                                        Spacer(Modifier.height(2.dp))
                                        Text(
                                            peer.deviceName,
                                            fontWeight = FontWeight.Bold,
                                            fontSize = 18.sp,
                                            color = p.textPrimary,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis
                                        )
                                        Text(
                                            text = if (peer.online) {
                                                "${peer.platform} • Online at ${peer.ip}"
                                            } else {
                                                "${peer.platform} • Waiting for Hotspot or Wi-Fi"
                                            },
                                            color = if (peer.online) p.success else p.warning,
                                            fontSize = 12.5.sp
                                        )
                                    }
                                    Spacer(Modifier.width(10.dp))
                                    Column(horizontalAlignment = Alignment.End) {
                                        Button(
                                            onClick = { confirmUnpair = true },
                                            colors = ButtonDefaults.buttonColors(
                                                containerColor = p.dangerBg,
                                                contentColor = Color.White
                                            ),
                                            shape = RoundedCornerShape(10.dp),
                                            contentPadding = PaddingValues(horizontal = 14.dp, vertical = 8.dp)
                                        ) {
                                            Text("Unpair", fontWeight = FontWeight.Bold, fontSize = 12.5.sp)
                                        }
                                        if (!peer.online) {
                                            Spacer(Modifier.height(4.dp))
                                            TextButton(
                                                onClick = { app.triggerDiscovery() },
                                                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp)
                                            ) {
                                                Icon(Icons.Rounded.Refresh, contentDescription = null, tint = p.accent, modifier = Modifier.size(16.dp))
                                                Spacer(Modifier.width(4.dp))
                                                Text("Scan LAN", color = p.accent, fontSize = 12.sp)
                                            }
                                        }
                                    }
                                }
                            } else {
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    verticalAlignment = Alignment.CenterVertically
                                ) {
                                    Text(
                                        "Nearby Devices",
                                        fontWeight = FontWeight.Bold,
                                        fontSize = 16.sp,
                                        color = p.textPrimary
                                    )
                                    if (state.isListening) {
                                        TextButton(onClick = { app.triggerDiscovery() }) {
                                            Icon(Icons.Rounded.Refresh, contentDescription = null, tint = p.accent, modifier = Modifier.size(16.dp))
                                            Spacer(Modifier.width(4.dp))
                                            Text("Scan LAN", color = p.accent, fontSize = 12.5.sp)
                                        }
                                    }
                                }
                                if (!state.isListening) {
                                    Text(
                                        "Listener is paused. Turn on the switch above to detect your Windows laptop over Hotspot or Wi-Fi.",
                                        color = p.textMuted,
                                        fontSize = 12.5.sp
                                    )
                                } else if (state.discoveredPeers.isEmpty()) {
                                    Text(
                                        "Connect your phone and Windows laptop to the same Hotspot or Wi-Fi to detect automatically.",
                                        color = p.textMuted,
                                        fontSize = 12.5.sp
                                    )
                                } else {
                                    Spacer(Modifier.height(8.dp))
                                    state.discoveredPeers.forEach { d ->
                                        Spacer(Modifier.height(6.dp))
                                        Row(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .clip(RoundedCornerShape(12.dp))
                                                .background(p.surfaceAlt)
                                                .border(1.dp, p.border, RoundedCornerShape(12.dp))
                                                .padding(horizontal = 12.dp, vertical = 10.dp),
                                            verticalAlignment = Alignment.CenterVertically
                                        ) {
                                            Column(modifier = Modifier.weight(1f)) {
                                                Text(
                                                    d.deviceName,
                                                    color = p.textPrimary,
                                                    fontWeight = FontWeight.SemiBold,
                                                    maxLines = 1,
                                                    overflow = TextOverflow.Ellipsis
                                                )
                                                Text(
                                                    "${d.platform} at ${d.ip}",
                                                    color = p.textMuted,
                                                    fontSize = 12.sp
                                                )
                                            }
                                            Button(
                                                enabled = !state.isPairing,
                                                onClick = { app.startPairing(d.deviceId) },
                                                colors = ButtonDefaults.buttonColors(
                                                    containerColor = p.accent,
                                                    contentColor = p.accentText,
                                                    disabledContainerColor = p.surface,
                                                    disabledContentColor = p.textMuted
                                                ),
                                                shape = RoundedCornerShape(10.dp),
                                                contentPadding = PaddingValues(horizontal = 14.dp, vertical = 8.dp)
                                            ) {
                                                Text(
                                                    if (state.isPairing) "Pairing..." else "Pair",
                                                    fontWeight = FontWeight.Bold
                                                )
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // Quick Send Card
                    item {
                        StyledCard(p) {
                            val peerOnline = state.pairedPeer?.online == true
                            val canSend = peerOnline && !state.preparingSend
                            Text(
                                "Send Files or Folders",
                                fontWeight = FontWeight.Bold,
                                fontSize = 16.sp,
                                color = p.textPrimary
                            )
                            Spacer(Modifier.height(4.dp))
                            Text(
                                when {
                                    peerOnline -> "Transfer directly over LAN or use Android's Share Sheet anytime."
                                    state.pairedPeer != null -> "Waiting for ${state.pairedPeer.deviceName} on Hotspot or Wi-Fi..."
                                    else -> "Pair your Windows laptop above first to start transferring."
                                },
                                color = p.textMuted,
                                fontSize = 12.5.sp
                            )
                            Spacer(Modifier.height(14.dp))
                            if (state.preparingSend) {
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.Center,
                                    verticalAlignment = Alignment.CenterVertically
                                ) {
                                    CircularProgressIndicator(
                                        color = p.accent,
                                        strokeWidth = 2.dp,
                                        modifier = Modifier.size(18.dp)
                                    )
                                    Spacer(Modifier.width(10.dp))
                                    Text("Preparing files...", color = p.accent, fontSize = 13.sp)
                                }
                                Spacer(Modifier.height(10.dp))
                            }
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(10.dp)
                            ) {
                                Button(
                                    enabled = canSend,
                                    onClick = { sendFilesPicker.launch(arrayOf("*/*")) },
                                    colors = ButtonDefaults.buttonColors(
                                        containerColor = p.accent,
                                        contentColor = p.accentText,
                                        disabledContainerColor = p.surfaceAlt,
                                        disabledContentColor = p.textMuted
                                    ),
                                    shape = RoundedCornerShape(12.dp),
                                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 12.dp),
                                    modifier = Modifier.weight(1f).heightIn(min = 48.dp)
                                ) {
                                    Icon(Icons.Rounded.UploadFile, contentDescription = null, modifier = Modifier.size(18.dp))
                                    Spacer(Modifier.width(6.dp))
                                    Text(
                                        "Send files",
                                        fontWeight = FontWeight.Bold,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                }
                                OutlinedButton(
                                    enabled = canSend,
                                    onClick = { sendFolderPicker.launch(null) },
                                    colors = ButtonDefaults.outlinedButtonColors(
                                        containerColor = p.surfaceAlt,
                                        contentColor = p.textPrimary,
                                        disabledContainerColor = p.surfaceAlt,
                                        disabledContentColor = p.textMuted
                                    ),
                                    border = BorderStroke(1.3.dp, if (canSend) p.accent else p.border),
                                    shape = RoundedCornerShape(12.dp),
                                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 12.dp),
                                    modifier = Modifier.weight(1f).heightIn(min = 48.dp)
                                ) {
                                    Icon(Icons.Rounded.CreateNewFolder, contentDescription = null, modifier = Modifier.size(18.dp))
                                    Spacer(Modifier.width(6.dp))
                                    Text(
                                        "Send folder",
                                        fontWeight = FontWeight.Bold,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                }
                            }
                        }
                    }

                    // Compact Save Destination Strip
                    item {
                        StyledCard(p) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Column(modifier = Modifier.weight(1f)) {
                                    Text("Incoming Save Location", color = p.textMuted, fontSize = 12.sp)
                                    Spacer(Modifier.height(2.dp))
                                    val destText = when {
                                        !state.destinationConfigured && state.saveFolderLabel != null ->
                                            "Permission expired — re-select ${state.saveFolderLabel}"
                                        state.saveFolderLabel != null && state.useSubfolder ->
                                            "${state.saveFolderLabel}/LinkJet"
                                        state.saveFolderLabel != null ->
                                            state.saveFolderLabel
                                        else -> "Not selected yet (required to receive)"
                                    }
                                    Text(
                                        destText,
                                        color = if (state.destinationConfigured) p.textPrimary else p.warning,
                                        fontWeight = FontWeight.SemiBold,
                                        fontSize = 13.sp,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                }
                                Spacer(Modifier.width(8.dp))
                                OutlinedButton(
                                    onClick = { saveFolderPicker.launch(null) },
                                    border = BorderStroke(1.dp, p.border),
                                    shape = RoundedCornerShape(10.dp)
                                ) {
                                    Text("Change", color = p.accent, fontWeight = FontWeight.SemiBold)
                                }
                            }
                        }
                    }
                }

                DashboardTab.HISTORY -> {
                    item {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(
                                "Transfer History (${state.recentTransfers.size})",
                                fontWeight = FontWeight.Bold,
                                fontSize = 17.sp,
                                color = p.textPrimary
                            )
                            if (state.recentTransfers.isNotEmpty()) {
                                Button(
                                    onClick = { confirmClearHistory = true },
                                    colors = ButtonDefaults.buttonColors(
                                        containerColor = p.dangerBg,
                                        contentColor = Color.White
                                    ),
                                    shape = RoundedCornerShape(10.dp),
                                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp)
                                ) {
                                    Icon(Icons.Rounded.DeleteSweep, contentDescription = null, modifier = Modifier.size(16.dp))
                                    Spacer(Modifier.width(4.dp))
                                    Text("Clear history", fontWeight = FontWeight.Bold, fontSize = 12.5.sp)
                                }
                            }
                        }
                    }

                    if (state.recentTransfers.isEmpty()) {
                        item {
                            StyledCard(p) {
                                Column(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(vertical = 18.dp),
                                    horizontalAlignment = Alignment.CenterHorizontally
                                ) {
                                    Text(
                                        "No transfers recorded yet",
                                        color = p.textPrimary,
                                        fontWeight = FontWeight.Bold,
                                        fontSize = 15.sp
                                    )
                                    Spacer(Modifier.height(4.dp))
                                    Text(
                                        "Completed file and folder transfers will appear here.",
                                        color = p.textMuted,
                                        fontSize = 12.5.sp
                                    )
                                }
                            }
                        }
                    } else {
                        items(
                            items = state.recentTransfers,
                            key = { r -> "${r.id}_${r.fileName}_${r.timestampUnix}" }
                        ) { rec ->
                            RecentTransferRow(p, rec)
                        }
                    }
                }

                DashboardTab.SETTINGS -> {
                    // Theme Selector & Device Name
                    item {
                        StyledCard(p) {
                            Text(
                                "Appearance & Theme",
                                fontWeight = FontWeight.Bold,
                                fontSize = 16.sp,
                                color = p.textPrimary
                            )
                            Spacer(Modifier.height(10.dp))
                            LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                items(ThemeId.entries, key = { it.id }) { theme ->
                                    val selected = state.themeId == theme
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        modifier = Modifier
                                            .heightIn(min = 48.dp)
                                            .clip(RoundedCornerShape(12.dp))
                                            .background(if (selected) p.surfaceAlt else p.bg)
                                            .border(
                                                width = if (selected) 2.dp else 1.dp,
                                                color = if (selected) p.accent else p.border,
                                                shape = RoundedCornerShape(12.dp)
                                            )
                                            .selectable(
                                                selected = selected,
                                                role = Role.RadioButton,
                                                onClick = { app.setTheme(theme) }
                                            )
                                            .padding(horizontal = 12.dp, vertical = 9.dp)
                                    ) {
                                        Box(
                                            modifier = Modifier
                                                .size(14.dp)
                                                .clip(CircleShape)
                                                .background(Color(theme.swatchColor))
                                        )
                                        Spacer(Modifier.width(8.dp))
                                        Text(
                                            theme.label,
                                            color = p.textPrimary,
                                            fontWeight = if (selected) FontWeight.Bold else FontWeight.Medium,
                                            fontSize = 13.sp
                                        )
                                    }
                                }
                            }
                            Spacer(Modifier.height(12.dp))
                            var nameDraft by rememberSaveable(state.deviceName) {
                                mutableStateOf(state.deviceName)
                            }
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                OutlinedTextField(
                                    value = nameDraft,
                                    onValueChange = { if (it.length <= 64) nameDraft = it },
                                    singleLine = true,
                                    label = { Text("Device Name on LAN", color = p.textMuted) },
                                    colors = OutlinedTextFieldDefaults.colors(
                                        focusedTextColor = p.textPrimary,
                                        unfocusedTextColor = p.textPrimary,
                                        focusedBorderColor = p.accent,
                                        unfocusedBorderColor = p.border
                                    ),
                                    modifier = Modifier.weight(1f)
                                )
                                if (nameDraft.trim() != state.deviceName && nameDraft.isNotBlank()) {
                                    Spacer(Modifier.width(8.dp))
                                    Button(
                                        onClick = { app.setDeviceName(nameDraft) },
                                        colors = ButtonDefaults.buttonColors(
                                            containerColor = p.accent,
                                            contentColor = p.accentText
                                        ),
                                        shape = RoundedCornerShape(10.dp),
                                        modifier = Modifier.heightIn(min = 48.dp)
                                    ) {
                                        Text("Save", fontWeight = FontWeight.Bold)
                                    }
                                }
                            }
                        }
                    }

                    // Storage Card
                    item {
                        StyledCard(p) {
                            Text(
                                "Storage & Subfolder",
                                fontWeight = FontWeight.Bold,
                                fontSize = 16.sp,
                                color = p.textPrimary
                            )
                            Spacer(Modifier.height(4.dp))
                            Text(
                                text = state.saveFolderLabel?.let {
                                    if (state.destinationConfigured) "Save Folder: $it"
                                    else "Permission expired for $it — please pick again"
                                } ?: "Not selected yet",
                                color = if (state.destinationConfigured) p.textMuted else p.warning,
                                fontSize = 13.sp
                            )
                            Spacer(Modifier.height(10.dp))
                            Button(
                                onClick = { saveFolderPicker.launch(null) },
                                colors = ButtonDefaults.buttonColors(containerColor = p.accent),
                                shape = RoundedCornerShape(12.dp)
                            ) {
                                Icon(Icons.Rounded.FolderOpen, contentDescription = null, tint = p.accentText, modifier = Modifier.size(18.dp))
                                Spacer(Modifier.width(6.dp))
                                Text("Choose save folder", color = p.accentText, fontWeight = FontWeight.Bold)
                            }
                            Spacer(Modifier.height(10.dp))
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Text(
                                    "Save inside \"LinkJet\" subfolder",
                                    color = p.textPrimary,
                                    fontSize = 14.sp,
                                    modifier = Modifier.weight(1f)
                                )
                                Switch(
                                    checked = state.useSubfolder,
                                    onCheckedChange = { app.setUseSubfolder(it) },
                                    colors = SwitchDefaults.colors(
                                        checkedThumbColor = p.accentText,
                                        checkedTrackColor = p.accent
                                    )
                                )
                            }
                        }
                    }

                    // Notification Warning (if user denied)
                    if (notifDenied && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                        item {
                            StyledCard(p) {
                                Text(
                                    "Notifications Disabled",
                                    fontWeight = FontWeight.Bold,
                                    color = p.warning,
                                    fontSize = 15.sp
                                )
                                Spacer(Modifier.height(4.dp))
                                Text(
                                    "Allow notifications so LinkJet can show incoming Pairing PINs and file alerts when the screen is off.",
                                    color = p.textMuted,
                                    fontSize = 12.5.sp
                                )
                                Spacer(Modifier.height(8.dp))
                                OutlinedButton(
                                    onClick = {
                                        val i = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).apply {
                                            putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
                                        }
                                        context.startActivity(i)
                                    },
                                    border = BorderStroke(1.dp, p.warning)
                                ) {
                                    Text("Open Notification Settings", color = p.warning)
                                }
                            }
                        }
                    }

                    // Updates & About
                    item {
                        UpdateCard(
                            p = p,
                            updateUi = state.updateUi,
                            onCheck = { app.checkUpdates() },
                            onWhatsNew = { app.openWhatsNew() },
                            onInstall = { url -> app.downloadAndInstallUpdate(url) }
                        )
                    }
                }
            }
        }
    }
}
}

@Composable
private fun StyledCard(p: AppPalette, content: @Composable () -> Unit) {
    Card(
        colors = CardDefaults.cardColors(containerColor = p.surface),
        border = BorderStroke(1.dp, p.border),
        shape = RoundedCornerShape(16.dp),
        modifier = Modifier.fillMaxWidth()
    ) {
        Column(modifier = Modifier.padding(16.dp)) {
            content()
        }
    }
}

@Composable
private fun TopHeaderBar(
    p: AppPalette,
    isListening: Boolean,
    isOnline: Boolean,
    peerName: String?,
    isTransferring: Boolean,
    onToggleListener: (Boolean) -> Unit
) {
    val pulse = if (isListening) {
        val inf = rememberInfiniteTransition(label = "pulse")
        val anim by inf.animateFloat(
            initialValue = 0f,
            targetValue = 1f,
            animationSpec = infiniteRepeatable(
                animation = tween(1700, easing = LinearEasing),
                repeatMode = RepeatMode.Restart
            ),
            label = "ring"
        )
        anim
    } else {
        0f
    }
    val orbColor = when {
        !isListening -> p.textMuted
        isTransferring -> p.accentSecondary
        isOnline -> p.success
        else -> p.accent
    }

    Card(
        colors = CardDefaults.cardColors(containerColor = p.surface),
        border = BorderStroke(1.dp, p.border),
        shape = RoundedCornerShape(16.dp),
        modifier = Modifier.fillMaxWidth()
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier.size(42.dp)
            ) {
                Canvas(modifier = Modifier.fillMaxSize()) {
                    val c = Offset(size.width / 2f, size.height / 2f)
                    if (isListening) {
                        val radius = 14.dp.toPx() + pulse * 6.dp.toPx()
                        val alpha = (1f - pulse) * 0.55f
                        drawCircle(
                            color = orbColor.copy(alpha = alpha),
                            radius = radius,
                            center = c,
                            style = Stroke(width = 2.dp.toPx())
                        )
                    }
                    drawCircle(color = p.accent, radius = 16.dp.toPx(), center = c)
                    // Lightning bolt path in high-contrast p.accentText
                    val s = size.width
                    val path = Path().apply {
                        moveTo(s * 0.56f, s * 0.24f)
                        lineTo(s * 0.34f, s * 0.54f)
                        lineTo(s * 0.50f, s * 0.54f)
                        lineTo(s * 0.44f, s * 0.76f)
                        lineTo(s * 0.66f, s * 0.46f)
                        lineTo(s * 0.50f, s * 0.46f)
                        close()
                    }
                    drawPath(path, color = p.accentText)
                }
            }
            Spacer(Modifier.width(12.dp))
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    "LinkJet",
                    fontSize = 19.sp,
                    fontWeight = FontWeight.ExtraBold,
                    color = p.textPrimary
                )
                Text(
                    text = when {
                        isTransferring -> "LAN transfer active"
                        isOnline && peerName != null -> "Online • $peerName"
                        isListening -> "Ready on LAN • v${BuildConfig.VERSION_NAME}"
                        else -> "Listener paused"
                    },
                    fontSize = 12.sp,
                    color = orbColor,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }
            Switch(
                checked = isListening,
                onCheckedChange = onToggleListener,
                modifier = Modifier.semantics {
                    contentDescription = "Background LAN listener"
                },
                colors = SwitchDefaults.colors(
                    checkedThumbColor = p.accentText,
                    checkedTrackColor = p.accent
                )
            )
        }
    }
}

@Composable
private fun BottomTabBar(
    p: AppPalette,
    activeTab: DashboardTab,
    historyCount: Int,
    hasUpdate: Boolean,
    onSelect: (DashboardTab) -> Unit
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(p.surface)
    ) {
        HorizontalDivider(thickness = 1.dp, color = p.border)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .widthIn(max = 640.dp)
                .align(Alignment.CenterHorizontally)
                .navigationBarsPadding()
                .displayCutoutPadding()
                .padding(horizontal = 12.dp, vertical = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            DashboardTab.entries.forEach { tab ->
                val selectedTab = activeTab == tab
                val badge = when {
                    tab == DashboardTab.HISTORY && historyCount > 0 -> " ($historyCount)"
                    tab == DashboardTab.SETTINGS && hasUpdate -> " !"
                    else -> ""
                }
                val talkBackDesc = when {
                    tab == DashboardTab.SETTINGS && hasUpdate -> "Settings, update available"
                    tab == DashboardTab.HISTORY && historyCount > 0 -> "History, $historyCount items"
                    else -> tab.label
                }
                Row(
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = 48.dp)
                        .clip(RoundedCornerShape(12.dp))
                        .background(if (selectedTab) p.accent else Color.Transparent)
                        .selectable(
                            selected = selectedTab,
                            role = Role.Tab,
                            onClick = { onSelect(tab) }
                        )
                        .semantics {
                            selected = selectedTab
                            contentDescription = talkBackDesc
                        }
                        .padding(horizontal = 6.dp, vertical = 10.dp),
                    horizontalArrangement = Arrangement.Center,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Icon(
                        imageVector = tab.icon,
                        contentDescription = null,
                        tint = if (selectedTab) p.accentText else p.textMuted,
                        modifier = Modifier.size(18.dp)
                    )
                    Spacer(Modifier.width(5.dp))
                    Text(
                        "${tab.label}$badge",
                        color = if (selectedTab) p.accentText else p.textMuted,
                        fontWeight = if (selectedTab) FontWeight.Bold else FontWeight.Medium,
                        fontSize = 13.sp,
                        maxLines = 1,
                        softWrap = false,
                        overflow = TextOverflow.Ellipsis
                    )
                }
            }
        }
    }
}

@Composable
private fun ActiveTransferCard(
    p: AppPalette,
    transfer: ActiveTransferUi,
    onCancel: () -> Unit
) {
    val rawPct = if (transfer.totalBytes > 0) {
        (transfer.bytesDone.toFloat() / transfer.totalBytes.toFloat()).coerceIn(0f, 1f)
    } else 0f
    val animPct by animateFloatAsState(targetValue = rawPct, animationSpec = tween(180), label = "pct")
    val dirLabel = if (transfer.outgoing) "Sending" else "Receiving"

    Card(
        colors = CardDefaults.cardColors(containerColor = p.surfaceAlt),
        border = BorderStroke(1.5.dp, p.accent),
        shape = RoundedCornerShape(16.dp),
        modifier = Modifier.fillMaxWidth()
    ) {
        Column(modifier = Modifier.padding(16.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        String.format(
                            Locale.US,
                            "%s • %.1f MB/s (%d%%)",
                            dirLabel,
                            transfer.speedMbps,
                            (rawPct * 100).toInt()
                        ),
                        color = p.accent,
                        fontWeight = FontWeight.Bold,
                        fontSize = 14.5.sp
                    )
                    Text(
                        "${formatBytes(transfer.bytesDone)} / ${formatBytes(transfer.totalBytes)}",
                        color = p.textMuted,
                        fontSize = 12.sp
                    )
                }
                Spacer(Modifier.width(8.dp))
                Button(
                    onClick = onCancel,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = p.dangerBg,
                        contentColor = Color.White
                    ),
                    shape = RoundedCornerShape(10.dp),
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp)
                ) {
                    Icon(Icons.Rounded.Close, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(4.dp))
                    Text("Cancel", fontWeight = FontWeight.Bold)
                }
            }
            Spacer(Modifier.height(10.dp))
            LinearProgressIndicator(
                progress = { animPct },
                color = p.accent,
                trackColor = p.bg,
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
    p: AppPalette,
    updateUi: UpdateUiState,
    onCheck: () -> Unit,
    onWhatsNew: () -> Unit,
    onInstall: (String) -> Unit
) {
    StyledCard(p) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    "Updates & About",
                    fontWeight = FontWeight.Bold,
                    fontSize = 16.sp,
                    color = p.textPrimary
                )
                Text(
                    "v${BuildConfig.VERSION_NAME} • Publisher: Sumit Solanki",
                    fontSize = 12.5.sp,
                    color = p.textMuted
                )
            }
        }
        Spacer(Modifier.height(10.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (updateUi !is UpdateUiState.Checking && updateUi !is UpdateUiState.Downloading) {
                Button(
                    onClick = onCheck,
                    colors = ButtonDefaults.buttonColors(containerColor = p.accent),
                    shape = RoundedCornerShape(10.dp)
                ) {
                    Text("Check for updates", color = p.accentText, fontWeight = FontWeight.Bold, fontSize = 13.sp)
                }
            }
            OutlinedButton(
                onClick = onWhatsNew,
                border = BorderStroke(1.dp, p.border),
                shape = RoundedCornerShape(10.dp)
            ) {
                Text("What's New", color = p.textPrimary, fontSize = 13.sp)
            }
        }

        when (updateUi) {
            UpdateUiState.Idle -> {}
            UpdateUiState.Checking -> {
                Spacer(Modifier.height(8.dp))
                Text("Checking GitHub Releases...", color = p.accent, fontSize = 13.sp)
            }
            UpdateUiState.UpToDate -> {
                Spacer(Modifier.height(8.dp))
                Text("LinkJet is on the latest release.", color = p.success, fontSize = 13.sp)
            }
            is UpdateUiState.Error -> {
                Spacer(Modifier.height(8.dp))
                Text(updateUi.message, color = p.danger, fontSize = 12.5.sp)
            }
            is UpdateUiState.Downloading -> {
                Spacer(Modifier.height(8.dp))
                if (updateUi.progress >= 0f) {
                    Text(
                        "Downloading APK (${(updateUi.progress * 100).toInt()}%)...",
                        color = p.accent,
                        fontSize = 13.sp
                    )
                    Spacer(Modifier.height(6.dp))
                    LinearProgressIndicator(
                        progress = { updateUi.progress },
                        color = p.success,
                        trackColor = p.bg,
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(8.dp)
                            .clip(RoundedCornerShape(4.dp))
                    )
                } else {
                    Text("Downloading APK...", color = p.accent, fontSize = 13.sp)
                    Spacer(Modifier.height(6.dp))
                    LinearProgressIndicator(
                        color = p.success,
                        trackColor = p.bg,
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(8.dp)
                            .clip(RoundedCornerShape(4.dp))
                    )
                }
            }
            is UpdateUiState.Available -> {
                Spacer(Modifier.height(10.dp))
                Text(
                    "New Release Ready: ${updateUi.release.tagName}",
                    color = p.success,
                    fontWeight = FontWeight.Bold,
                    fontSize = 14.sp
                )
                Spacer(Modifier.height(6.dp))
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 140.dp)
                        .clip(RoundedCornerShape(10.dp))
                        .background(p.surfaceAlt)
                        .verticalScroll(rememberScrollState())
                        .padding(10.dp)
                ) {
                    Text(updateUi.release.changelog, color = p.textMuted, fontSize = 12.5.sp)
                }
                Spacer(Modifier.height(10.dp))
                Button(
                    onClick = { onInstall(updateUi.release.apkUrl) },
                    colors = ButtonDefaults.buttonColors(containerColor = p.success),
                    shape = RoundedCornerShape(12.dp)
                ) {
                    Icon(Icons.Rounded.SystemUpdate, contentDescription = null, tint = Color(0xFF090D16), modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Download & Update APK", color = Color(0xFF090D16), fontWeight = FontWeight.Bold)
                }
            }
        }
    }
}

@Composable
private fun RecentTransferRow(p: AppPalette, rec: FfiTransferRecord) {
    Card(
        colors = CardDefaults.cardColors(containerColor = p.surface),
        border = BorderStroke(1.dp, p.border),
        shape = RoundedCornerShape(14.dp),
        modifier = Modifier.fillMaxWidth()
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(12.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            Icon(
                imageVector = if (rec.outgoing) Icons.Rounded.ArrowUpward else Icons.Rounded.ArrowDownward,
                contentDescription = if (rec.outgoing) "Sent" else "Received",
                tint = if (rec.outgoing) p.accent else p.success,
                modifier = Modifier.size(20.dp)
            )
            Spacer(Modifier.width(10.dp))
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    rec.fileName,
                    fontWeight = FontWeight.SemiBold,
                    color = p.textPrimary,
                    fontSize = 14.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
                val sub = rec.destinationPath ?: "${rec.peerName}"
                Text(
                    sub,
                    color = p.textMuted,
                    fontSize = 11.5.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }
            Spacer(Modifier.width(8.dp))
            Text(
                text = formatBytes(rec.totalBytes.toLong()),
                color = p.accent,
                fontWeight = FontWeight.SemiBold,
                fontSize = 12.5.sp
            )
        }
    }
}

@Composable
private fun PinDialog(
    p: AppPalette,
    prompt: PinPromptUi,
    onDismiss: () -> Unit,
    onSubmit: (String) -> Unit
) {
    var pinInput by rememberSaveable(prompt.sessionId, prompt.errorHint) { mutableStateOf("") }
    AlertDialog(
        containerColor = p.surface,
        titleContentColor = p.textPrimary,
        textContentColor = p.textPrimary,
        onDismissRequest = onDismiss,
        title = { Text("Pair with ${prompt.peerName}", fontWeight = FontWeight.Bold) },
        text = {
            if (prompt.displayPin != null) {
                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text(
                        "Enter this 4-digit PIN on ${prompt.peerName}:",
                        color = p.textMuted
                    )
                    Spacer(Modifier.height(12.dp))
                    Box(
                        modifier = Modifier
                            .clip(RoundedCornerShape(14.dp))
                            .background(p.surfaceAlt)
                            .border(1.5.dp, p.accent, RoundedCornerShape(14.dp))
                            .padding(horizontal = 28.dp, vertical = 12.dp)
                    ) {
                        Text(
                            prompt.displayPin,
                            fontSize = 36.sp,
                            fontWeight = FontWeight.ExtraBold,
                            color = p.accent
                        )
                    }
                }
            } else {
                Column {
                    Text(
                        "Enter the 4-digit PIN shown on ${prompt.peerName}:",
                        color = p.textMuted
                    )
                    prompt.errorHint?.let { err ->
                        Spacer(Modifier.height(6.dp))
                        Text(err, color = p.danger, fontSize = 12.5.sp, fontWeight = FontWeight.Medium)
                    }
                    Spacer(Modifier.height(10.dp))
                    OutlinedTextField(
                        value = pinInput,
                        onValueChange = { if (it.length <= 4 && it.all(Char::isDigit)) pinInput = it },
                        keyboardOptions = KeyboardOptions(
                            keyboardType = KeyboardType.Number,
                            imeAction = ImeAction.Done
                        ),
                        keyboardActions = KeyboardActions(
                            onDone = { if (pinInput.length == 4) onSubmit(pinInput) }
                        ),
                        singleLine = true,
                        label = { Text("4-digit PIN", color = p.textMuted) },
                        colors = OutlinedTextFieldDefaults.colors(
                            focusedTextColor = p.textPrimary,
                            unfocusedTextColor = p.textPrimary,
                            focusedBorderColor = p.accent,
                            unfocusedBorderColor = p.border
                        )
                    )
                }
            }
        },
        confirmButton = {
            if (prompt.displayPin != null) {
                Button(
                    onClick = onDismiss,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = p.accent,
                        contentColor = p.accentText
                    )
                ) { Text("OK", fontWeight = FontWeight.Bold) }
            } else {
                Button(
                    enabled = pinInput.length == 4,
                    onClick = { onSubmit(pinInput) },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = p.accent,
                        contentColor = p.accentText,
                        disabledContainerColor = p.surfaceAlt,
                        disabledContentColor = p.textMuted
                    )
                ) { Text("Verify & Pair", fontWeight = FontWeight.Bold) }
            }
        },
        dismissButton = {
            if (prompt.displayPin == null) {
                TextButton(onClick = onDismiss) { Text("Cancel", color = p.textMuted) }
            }
        }
    )
}

@Composable
private fun WhatsNewDialog(
    p: AppPalette,
    notes: String,
    onDismiss: () -> Unit
) {
    AlertDialog(
        containerColor = p.surface,
        titleContentColor = p.textPrimary,
        textContentColor = p.textPrimary,
        onDismissRequest = onDismiss,
        title = {
            Column {
                Text("What's New in LinkJet", fontWeight = FontWeight.Bold)
                Text(
                    "v${BuildConfig.VERSION_NAME} • Publisher: Sumit Solanki",
                    fontSize = 12.sp,
                    color = p.textMuted
                )
            }
        },
        text = {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 280.dp)
                    .verticalScroll(rememberScrollState())
            ) {
                Text(notes, color = p.textPrimary, fontSize = 13.sp, lineHeight = 19.sp)
            }
        },
        confirmButton = {
            Button(
                onClick = onDismiss,
                colors = ButtonDefaults.buttonColors(containerColor = p.accent)
            ) {
                Text("Got it", color = p.accentText, fontWeight = FontWeight.Bold)
            }
        }
    )
}

private fun formatBytes(bytes: Long): String {
    if (bytes <= 0L) return "0 B"
    if (bytes < 1024L) return "$bytes B"
    val kb = bytes / 1024.0
    if (kb < 1024.0) return String.format(Locale.US, "%.1f KB", kb)
    val mb = kb / 1024.0
    if (mb < 1024.0) return String.format(Locale.US, "%.1f MB", mb)
    return String.format(Locale.US, "%.2f GB", mb / 1024.0)
}
