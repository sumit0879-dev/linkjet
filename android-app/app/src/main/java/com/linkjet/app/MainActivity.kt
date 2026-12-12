package com.linkjet.app

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import com.linkjet.app.service.LinkJetForegroundService
import uniffi.linkjet_core.FfiTransferRecord

class MainActivity : ComponentActivity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val app = application as LinkJetApp
        LinkJetForegroundService.start(this)

        setContent {
            MaterialTheme {
                LinkJetDashboard(app)
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun LinkJetDashboard(app: LinkJetApp) {
    val state by app.uiState.collectAsState()

    val notifPermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { }

    val folderPicker = rememberLauncherForActivityResult(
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

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("LinkJet", fontWeight = FontWeight.Bold) },
                actions = {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.padding(end = 12.dp)
                    ) {
                        Text(
                            text = if (state.isListening) "Listening" else "Paused",
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.padding(end = 8.dp)
                        )
                        Switch(
                            checked = state.isListening,
                            onCheckedChange = { enabled ->
                                if (enabled) {
                                    LinkJetForegroundService.start(app)
                                } else {
                                    LinkJetForegroundService.stop(app)
                                }
                            }
                        )
                    }
                }
            )
        }
    ) { padding ->
        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            state.statusBanner?.let { banner ->
                item {
                    Card(modifier = Modifier.fillMaxWidth()) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(12.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(banner, modifier = Modifier.weight(1f))
                            TextButton(onClick = { app.clearBanner() }) { Text("OK") }
                        }
                    }
                }
            }

            // Paired Laptop Status Card
            item {
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.padding(16.dp)) {
                        Text(
                            "Paired Laptop",
                            style = MaterialTheme.typography.titleMedium,
                            fontWeight = FontWeight.SemiBold
                        )
                        Spacer(Modifier.height(6.dp))
                        val paired = state.pairedPeer
                        if (paired != null) {
                            Text("${paired.deviceName} • ${if (paired.online) "Online (${paired.ip})" else "Offline"}")
                            Spacer(Modifier.height(8.dp))
                            OutlinedButton(onClick = {
                                runCatching {
                                    app.engine.unpair()
                                    app.refreshStateFromEngine()
                                }.onFailure { app.showErrorBanner("Unpair error: ${it.message}") }
                            }) {
                                Text("Unpair Laptop")
                            }
                        } else {
                            val candidate = state.discoveredPeers.firstOrNull()
                            if (candidate != null) {
                                Text("Found on LAN: ${candidate.deviceName} (${candidate.ip})")
                                Spacer(Modifier.height(8.dp))
                                Button(onClick = {
                                    runCatching {
                                        app.engine.startPairing(candidate.deviceId)
                                    }.onFailure { app.showErrorBanner("Pairing error: ${it.message}") }
                                }) {
                                    Text("Pair with 4-Digit PIN")
                                }
                            } else {
                                Text("No laptop detected yet. Connect Hotspot/Wi-Fi and open LinkJet on Windows.")
                                Spacer(Modifier.height(8.dp))
                                OutlinedButton(onClick = { app.engine.triggerDiscovery() }) {
                                    Text("Scan Now")
                                }
                            }
                        }
                    }
                }
            }

            // Save Destination & Subfolder Toggle Card
            item {
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.padding(16.dp)) {
                        Text(
                            "Save Location",
                            style = MaterialTheme.typography.titleMedium,
                            fontWeight = FontWeight.SemiBold
                        )
                        Spacer(Modifier.height(4.dp))
                        Text(
                            text = state.saveFolderLabel ?: "Not selected yet (required to auto-accept files)",
                            style = MaterialTheme.typography.bodyMedium
                        )
                        Spacer(Modifier.height(8.dp))
                        Button(onClick = { folderPicker.launch(null) }) {
                            Text(if (state.saveFolderLabel == null) "Select Save Folder" else "Change Folder")
                        }
                        Spacer(Modifier.height(10.dp))
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text("Save inside \"LinkJet\" subfolder")
                            Switch(
                                checked = state.useSubfolder,
                                onCheckedChange = { enabled ->
                                    runCatching {
                                        app.engine.setUseSubfolder(enabled)
                                        app.refreshStateFromEngine()
                                    }.onFailure { app.showErrorBanner("Settings error: ${it.message}") }
                                }
                            )
                        }
                    }
                }
            }

            // Active Transfer Progress
            state.activeTransfer?.let { tr ->
                item {
                    Card(modifier = Modifier.fillMaxWidth()) {
                        Column(modifier = Modifier.padding(16.dp)) {
                            Text(
                                "Transferring (${String.format("%.1f", tr.speedMbps)} MB/s)",
                                fontWeight = FontWeight.SemiBold
                            )
                            Spacer(Modifier.height(8.dp))
                            val pct = if (tr.totalBytes > 0) {
                                (tr.bytesDone.toFloat() / tr.totalBytes.toFloat()).coerceIn(0f, 1f)
                            } else 0f
                            LinearProgressIndicator(
                                progress = { pct },
                                modifier = Modifier.fillMaxWidth()
                            )
                        }
                    }
                }
            }

            // Recent Transfers
            item {
                Text(
                    "Recent Transfers",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold
                )
            }
            if (state.recentTransfers.isEmpty()) {
                item {
                    Text(
                        "No transfers yet. Use Android Share Sheet to send files in 1 tap.",
                        style = MaterialTheme.typography.bodySmall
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
private fun RecentTransferRow(rec: FfiTransferRecord) {
    Card(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(12.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = "${if (rec.outgoing) "↑" else "↓"} ${rec.fileName}",
                    fontWeight = FontWeight.Medium
                )
                rec.destinationPath?.let { path ->
                    Text(path, style = MaterialTheme.typography.bodySmall)
                }
            }
            Text(
                text = formatBytes(rec.totalBytes.toLong()),
                style = MaterialTheme.typography.bodySmall
            )
        }
    }
}

@Composable
private fun PinDialog(
    prompt: PinPromptUi,
    onDismiss: () -> Unit,
    onSubmit: (String) -> Unit
) {
    var pinInput by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Pair with ${prompt.peerName}") },
        text = {
            if (prompt.displayPin != null) {
                Text(
                    "Enter this 4-digit PIN on ${prompt.peerName}:\n\n${prompt.displayPin}",
                    style = MaterialTheme.typography.headlineSmall
                )
            } else {
                Column {
                    Text("Enter the 4-digit PIN shown on ${prompt.peerName}:")
                    Spacer(Modifier.height(8.dp))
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
                Button(onClick = onDismiss) { Text("OK") }
            } else {
                Button(
                    enabled = pinInput.length == 4,
                    onClick = { onSubmit(pinInput) }
                ) { Text("Pair") }
            }
        },
        dismissButton = {
            if (prompt.displayPin == null) {
                TextButton(onClick = onDismiss) { Text("Cancel") }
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
