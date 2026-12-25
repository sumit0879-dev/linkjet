package com.linkjet.app

import android.app.Activity
import android.content.Intent
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.Gravity
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import android.widget.Toast
import com.linkjet.app.service.LinkJetForegroundService
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

class ShareActivity : Activity() {

    @Volatile
    private var handled = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        showPreparingView()
        handleShareIntent(intent)
    }

    override fun onNewIntent(intent: Intent?) {
        super.onNewIntent(intent)
        setIntent(intent)
        if (!handled) {
            handleShareIntent(intent)
        }
    }

    private fun showPreparingView() {
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            setBackgroundColor(Color.parseColor("#CC0F172A"))
            val pad = (resources.displayMetrics.density * 24).toInt()
            setPadding(pad, pad, pad, pad)
        }
        val spinner = ProgressBar(this)
        val label = TextView(this).apply {
            text = "Sending via LinkJet..."
            setTextColor(Color.WHITE)
            textSize = 15f
            val left = (resources.displayMetrics.density * 14).toInt()
            setPadding(left, 0, 0, 0)
        }
        root.addView(spinner)
        root.addView(label)
        setContentView(root)
    }

    private fun handleShareIntent(shareIntent: Intent?) {
        val uris = extractUris(shareIntent)
        if (uris.isEmpty()) {
            val sharedText = shareIntent?.getStringExtra(Intent.EXTRA_TEXT)
            if (!sharedText.isNullOrBlank()) {
                Toast.makeText(
                    this,
                    "LinkJet transfers files & folders. Share a file instead.",
                    Toast.LENGTH_LONG
                ).show()
            } else {
                startActivity(Intent(this, MainActivity::class.java))
            }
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

        handled = true
        runCatching { LinkJetForegroundService.start(this) }

        app.appScope.launch {
            try {
                // Keep ShareActivity alive until temporary URI permissions are opened into FDs!
                var waitMs = 0
                while (!app.uiState.value.isListening && waitMs < 3500) {
                    delay(100)
                    waitMs += 100
                }
                val fdItems = app.storageBridge.openOutgoingFdItems(uris)
                if (fdItems.isNotEmpty()) {
                    app.engine.sendFdItems(fdItems)
                    withContext(Dispatchers.Main) {
                        Toast.makeText(
                            applicationContext,
                            "Sending ${fdItems.size} item(s) via LinkJet...",
                            Toast.LENGTH_SHORT
                        ).show()
                    }
                }
            } catch (t: Throwable) {
                withContext(Dispatchers.Main) {
                    Toast.makeText(
                        applicationContext,
                        "LinkJet error: ${t.message}",
                        Toast.LENGTH_LONG
                    ).show()
                }
            } finally {
                withContext(Dispatchers.Main) {
                    if (!isFinishing && !isDestroyed) {
                        finish()
                    }
                }
            }
        }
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
