package com.linkjet.app

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.widget.Toast
import com.linkjet.app.service.LinkJetForegroundService
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

class ShareActivity : Activity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val uris = extractUris(intent)
        if (uris.isEmpty()) {
            startActivity(Intent(this, MainActivity::class.java))
            finish()
            return
        }

        val app = application as LinkJetApp
        if (app.engine.getPairedPeer() == null) {
            Toast.makeText(this, "Pair your Windows PC in LinkJet first", Toast.LENGTH_LONG).show()
            startActivity(Intent(this, MainActivity::class.java))
            finish()
            return
        }

        LinkJetForegroundService.start(this)
        Toast.makeText(this, "Sending ${uris.size} item(s) via LinkJet...", Toast.LENGTH_SHORT).show()

        app.appScope.launch {
            try {
                // Allow foreground service & Wi-Fi discovery brief startup window on cold start
                var waitMs = 0
                while (!app.uiState.value.isListening && waitMs < 2000) {
                    delay(100)
                    waitMs += 100
                }
                val fdItems = app.storageBridge.openOutgoingFdItems(uris)
                if (fdItems.isNotEmpty()) {
                    app.engine.sendFdItems(fdItems)
                }
            } catch (t: Throwable) {
                withContext(Dispatchers.Main) {
                    Toast.makeText(applicationContext, "LinkJet error: ${t.message}", Toast.LENGTH_LONG).show()
                }
            }
        }
        finish()
    }

    private fun extractUris(intent: Intent?): List<Uri> {
        if (intent == null) return emptyList()
        val collected = LinkedHashSet<Uri>()
        when (intent.action) {
            Intent.ACTION_SEND -> {
                getParcelableUri(intent, Intent.EXTRA_STREAM)?.let { collected.add(it) }
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                collected.addAll(getParcelableUriList(intent, Intent.EXTRA_STREAM))
            }
        }
        intent.clipData?.let { clip ->
            for (i in 0 until clip.itemCount) {
                clip.getItemAt(i)?.uri?.let { collected.add(it) }
            }
        }
        return collected.toList()
    }

    @Suppress("DEPRECATION")
    private fun getParcelableUri(intent: Intent, key: String): Uri? {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableExtra(key, Uri::class.java)
        } else {
            intent.getParcelableExtra(key)
        }
    }

    @Suppress("DEPRECATION")
    private fun getParcelableUriList(intent: Intent, key: String): List<Uri> {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableArrayListExtra(key, Uri::class.java) ?: emptyList()
        } else {
            intent.getParcelableArrayListExtra<Uri>(key) ?: emptyList()
        }
    }
}
