package com.linkjet.app.service

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import com.linkjet.app.LinkJetApp
import com.linkjet.app.MainActivity
import com.linkjet.app.R
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import uniffi.linkjet_core.FfiEngineEvent
import java.net.Inet4Address
import java.net.NetworkInterface
import java.util.Locale
import java.util.concurrent.atomic.AtomicInteger

class LinkJetForegroundService : Service() {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private lateinit var connectivityManager: ConnectivityManager
    private lateinit var notificationManager: NotificationManager
    private var multicastLock: WifiManager.MulticastLock? = null
    private var wifiLock: WifiManager.WifiLock? = null
    private var wakeLock: PowerManager.WakeLock? = null

    @Volatile
    private var activeNetwork: Network? = null

    @Volatile
    private var receivedBatchCount = 0

    private val networkCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            activeNetwork = network
            val lp = connectivityManager.getLinkProperties(network)
            (application as LinkJetApp).updateWifiNetwork(network, extractProbeIps(lp))
        }

        override fun onLinkPropertiesChanged(network: Network, linkProperties: LinkProperties) {
            if (activeNetwork == null || network == activeNetwork) {
                activeNetwork = network
                (application as LinkJetApp).updateWifiNetwork(network, extractProbeIps(linkProperties))
            }
        }

        override fun onLost(network: Network) {
            if (network == activeNetwork) {
                activeNetwork = null
                // Fall back to Hotspot/SoftAP interface subnet probes instead of empty list
                (application as LinkJetApp).updateWifiNetwork(null, collectLocalLanProbeIps())
            }
        }
    }

    private fun acquireTransferLocks() {
        runCatching {
            if (wakeLock == null) {
                val pm = applicationContext.getSystemService(Context.POWER_SERVICE) as PowerManager
                wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "LinkJet:TransferWake").apply {
                    setReferenceCounted(false)
                }
            }
            if (wakeLock?.isHeld == false) {
                wakeLock?.acquire(15 * 60 * 1000L)
            }
        }
        runCatching {
            if (wifiLock == null) {
                val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
                val mode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    WifiManager.WIFI_MODE_FULL_LOW_LATENCY
                } else {
                    @Suppress("DEPRECATION")
                    WifiManager.WIFI_MODE_FULL_HIGH_PERF
                }
                wifiLock = wm.createWifiLock(mode, "LinkJet:TransferWifi").apply {
                    setReferenceCounted(false)
                }
            }
            if (wifiLock?.isHeld == false) {
                wifiLock?.acquire()
            }
        }
    }

    private fun releaseTransferLocks() {
        runCatching {
            if (wakeLock?.isHeld == true) wakeLock?.release()
        }
        runCatching {
            if (wifiLock?.isHeld == true) wifiLock?.release()
        }
    }

    override fun onCreate() {
        super.onCreate()
        val myGen = serviceGen.incrementAndGet()
        connectivityManager = getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        notificationManager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        createChannels()

        val openAppIntent = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
            },
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )

        val notification = NotificationCompat.Builder(this, CHANNEL_LISTENER)
            .setSmallIcon(R.drawable.ic_stat_linkjet)
            .setContentTitle("LinkJet Active")
            .setContentText("Ready for instant LAN file transfer")
            .setOngoing(true)
            .setSilent(true)
            .setContentIntent(openAppIntent)
            .build()

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            ServiceCompat.startForeground(
                this,
                NOTIF_SERVICE_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
            )
        } else {
            startForeground(NOTIF_SERVICE_ID, notification)
        }

        runCatching {
            val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
            multicastLock = wm.createMulticastLock("LinkJetDiscovery").apply {
                setReferenceCounted(false)
                acquire()
            }
        }

        val app = application as LinkJetApp
        app.updateWifiNetwork(null, collectLocalLanProbeIps())

        val wifiReq = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .build()
        runCatching {
            connectivityManager.registerNetworkCallback(wifiReq, networkCallback)
        }

        app.appScope.launch {
            if (serviceGen.get() != myGen) return@launch
            try {
                app.ensureListeningStarted()
            } catch (t: Throwable) {
                postAlertNotification(
                    nextAlertId(),
                    "LinkJet Listener Error",
                    t.message ?: "Failed to start listener",
                    highPriority = true
                )
                stopSelf()
            }
        }

        scope.launch {
            app.alerts.collect { event ->
                when (event) {
                    is FfiEngineEvent.PairingPinDisplay -> postPinNotification(
                        title = "LinkJet Pairing PIN: ${event.pin}",
                        body = "Enter PIN ${event.pin} on ${event.peerName} to connect."
                    )

                    is FfiEngineEvent.PairingPinInputRequired -> postPinNotification(
                        title = "LinkJet Pairing Request",
                        body = "Tap to enter the 4-digit PIN from ${event.peerName}."
                    )

                    is FfiEngineEvent.PairingCompleted,
                    is FfiEngineEvent.PairingFailed,
                    is FfiEngineEvent.Unpaired -> {
                        notificationManager.cancel(NOTIF_PIN_ID)
                    }

                    is FfiEngineEvent.DestinationNotConfigured -> postAlertNotification(
                        nextAlertId(),
                        "Select Save Folder",
                        "Tap to pick a destination folder for incoming LinkJet files.",
                        highPriority = true
                    )

                    is FfiEngineEvent.TransferStarted -> {
                        acquireTransferLocks()
                        if (!event.outgoing) {
                            receivedBatchCount = 0
                        }
                        postTransferProgressNotification(event.outgoing, 0, event.totalBytes.toLong(), 0.0)
                    }

                    is FfiEngineEvent.TransferProgress -> {
                        val pct = if (event.totalBytes > 0uL) {
                            ((event.bytesDone.toDouble() / event.totalBytes.toDouble()) * 100.0)
                                .toInt()
                                .coerceIn(0, 100)
                        } else 0
                        postTransferProgressNotification(
                            event.outgoing,
                            pct,
                            event.totalBytes.toLong(),
                            event.speedBps / (1024.0 * 1024.0)
                        )
                    }

                    is FfiEngineEvent.FileCommitted -> if (!event.outgoing) {
                        receivedBatchCount++
                        if (receivedBatchCount == 1) {
                            postAlertNotification(
                                NOTIF_BATCH_ALERT_ID,
                                "Received ${event.fileName}",
                                "Saved to ${event.finalPath}",
                                highPriority = false
                            )
                        }
                    }

                    is FfiEngineEvent.TransferCompleted -> {
                        releaseTransferLocks()
                        notificationManager.cancel(NOTIF_TRANSFER_ID)
                        if (event.outgoing) {
                            postAlertNotification(
                                nextAlertId(),
                                "Sent via LinkJet",
                                "Files sent and verified.",
                                highPriority = false
                            )
                        } else {
                            if (receivedBatchCount > 1) {
                                postAlertNotification(
                                    NOTIF_BATCH_ALERT_ID,
                                    "Received $receivedBatchCount files",
                                    "All files verified and saved via LinkJet.",
                                    highPriority = false
                                )
                            }
                            receivedBatchCount = 0
                        }
                    }

                    is FfiEngineEvent.TransferCancelled -> {
                        releaseTransferLocks()
                        notificationManager.cancel(NOTIF_TRANSFER_ID)
                        receivedBatchCount = 0
                        postAlertNotification(
                            nextAlertId(),
                            "LinkJet Transfer Cancelled",
                            "Transfer was cancelled.",
                            highPriority = false
                        )
                    }

                    is FfiEngineEvent.TransferError -> {
                        releaseTransferLocks()
                        notificationManager.cancel(NOTIF_TRANSFER_ID)
                        receivedBatchCount = 0
                        postAlertNotification(
                            nextAlertId(),
                            "LinkJet Transfer Error",
                            event.message,
                            highPriority = true
                        )
                    }

                    else -> {}
                }
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_CANCEL_TRANSFER -> {
                val app = application as LinkJetApp
                app.cancelActiveTransfer()
                return START_STICKY
            }
        }
        (application as LinkJetApp).triggerDiscovery()
        return START_STICKY
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        postAlertNotification(
            nextAlertId(),
            "LinkJet Listener Paused",
            "Android paused background sync after 6 hours. Tap to resume LinkJet.",
            highPriority = true
        )
        stopSelf()
        super.onTimeout(startId, fgsType)
    }

    override fun onDestroy() {
        val deadGen = serviceGen.get()
        releaseTransferLocks()
        notificationManager.cancel(NOTIF_TRANSFER_ID)
        try {
            connectivityManager.unregisterNetworkCallback(networkCallback)
        } catch (_: Throwable) {
        }
        try {
            if (multicastLock?.isHeld == true) {
                multicastLock?.release()
            }
        } catch (_: Throwable) {
        }
        scope.cancel()

        val app = application as LinkJetApp
        app.appScope.launch {
            if (serviceGen.get() == deadGen) {
                app.ensureListeningStopped()
            }
        }
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun extractProbeIps(lp: LinkProperties?): List<String> {
        val ips = LinkedHashSet<String>()
        if (lp != null) {
            for (route in lp.routes) {
                val gw = route.gateway
                if (gw is Inet4Address && !gw.isAnyLocalAddress && !gw.isLoopbackAddress) {
                    gw.hostAddress?.let { ips.add(it) }
                }
            }
            for (la in lp.linkAddresses) {
                val addr = la.address
                if (addr is Inet4Address && !addr.isLoopbackAddress && !addr.isLinkLocalAddress) {
                    val bcast = computeBroadcast(addr, la.prefixLength)
                    if (bcast != null) ips.add(bcast)
                }
            }
        }
        ips.addAll(collectLocalLanProbeIps())
        return ips.toList()
    }

    private fun collectLocalLanProbeIps(): List<String> {
        val ips = LinkedHashSet<String>()
        runCatching {
            val ifaces = NetworkInterface.getNetworkInterfaces() ?: return emptyList()
            while (ifaces.hasMoreElements()) {
                val ni = ifaces.nextElement()
                if (!ni.isUp || ni.isLoopback) continue
                val n = ni.name.lowercase(Locale.US)
                // Focus on Wi-Fi / Hotspot SoftAP / P2P / Ethernet LAN interfaces (skip cellular rmnet/ccmni).
                val isLan = n.startsWith("wlan") || n.startsWith("ap") || n.startsWith("softap") ||
                    n.startsWith("swlan") || n.startsWith("p2p") || n.startsWith("eth")
                if (!isLan) continue
                for (ia in ni.interfaceAddresses) {
                    val addr = ia.address
                    if (addr is Inet4Address && !addr.isLoopbackAddress && !addr.isLinkLocalAddress) {
                        ia.broadcast?.hostAddress?.let { ips.add(it) }
                        computeBroadcast(addr, ia.networkPrefixLength.toInt())?.let { ips.add(it) }
                    }
                }
            }
        }
        return ips.toList()
    }

    private fun computeBroadcast(addr: Inet4Address, prefixLen: Int): String? {
        if (prefixLen <= 0 || prefixLen >= 32) return null
        val bytes = addr.address
        val ipInt = ((bytes[0].toInt() and 0xFF) shl 24) or
            ((bytes[1].toInt() and 0xFF) shl 16) or
            ((bytes[2].toInt() and 0xFF) shl 8) or
            (bytes[3].toInt() and 0xFF)
        val mask = (-1) shl (32 - prefixLen)
        val bcast = ipInt or mask.inv()
        return String.format(
            Locale.US,
            "%d.%d.%d.%d",
            (bcast ushr 24) and 0xFF,
            (bcast ushr 16) and 0xFF,
            (bcast ushr 8) and 0xFF,
            bcast and 0xFF
        )
    }

    private fun nextAlertId(): Int {
        return 1010 + (alertSeq.getAndIncrement() % 20)
    }

    private fun postTransferProgressNotification(
        outgoing: Boolean,
        pct: Int,
        totalBytes: Long,
        speedMbps: Double
    ) {
        val openIntent = PendingIntent.getActivity(
            this,
            NOTIF_TRANSFER_ID,
            Intent(this, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
            },
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val cancelIntent = PendingIntent.getService(
            this,
            NOTIF_TRANSFER_ID + 1,
            Intent(this, LinkJetForegroundService::class.java).apply {
                action = ACTION_CANCEL_TRANSFER
            },
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val dir = if (outgoing) "Sending via LinkJet" else "Receiving via LinkJet"
        val body = if (totalBytes > 0L) {
            String.format(Locale.US, "%d%% • %.1f MB/s", pct, speedMbps)
        } else {
            "Preparing transfer..."
        }
        val notif = NotificationCompat.Builder(this, CHANNEL_LISTENER)
            .setSmallIcon(R.drawable.ic_stat_linkjet)
            .setContentTitle(dir)
            .setContentText(body)
            .setProgress(100, pct, totalBytes <= 0L)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setContentIntent(openIntent)
            .addAction(0, "Cancel", cancelIntent)
            .build()
        notificationManager.notify(NOTIF_TRANSFER_ID, notif)
    }

    private fun createChannels() {
        val listenerChannel = NotificationChannel(
            CHANNEL_LISTENER,
            "LinkJet Background Listener",
            NotificationManager.IMPORTANCE_LOW
        )
        val alertChannel = NotificationChannel(
            CHANNEL_ALERTS,
            "LinkJet Pairing & Transfers",
            NotificationManager.IMPORTANCE_HIGH
        )
        notificationManager.createNotificationChannel(listenerChannel)
        notificationManager.createNotificationChannel(alertChannel)
    }

    private fun postPinNotification(title: String, body: String) {
        val fullScreenIntent = PendingIntent.getActivity(
            this,
            NOTIF_PIN_ID,
            Intent(this, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
            },
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val notif = NotificationCompat.Builder(this, CHANNEL_ALERTS)
            .setSmallIcon(R.drawable.ic_stat_linkjet)
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .setFullScreenIntent(fullScreenIntent, true)
            .setContentIntent(fullScreenIntent)
            .setAutoCancel(true)
            .build()
        notificationManager.notify(NOTIF_PIN_ID, notif)
    }

    private fun postAlertNotification(
        id: Int,
        title: String,
        body: String,
        highPriority: Boolean
    ) {
        val openIntent = PendingIntent.getActivity(
            this,
            id,
            Intent(this, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
            },
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val notif = NotificationCompat.Builder(this, CHANNEL_ALERTS)
            .setSmallIcon(R.drawable.ic_stat_linkjet)
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setPriority(if (highPriority) NotificationCompat.PRIORITY_HIGH else NotificationCompat.PRIORITY_DEFAULT)
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .setAutoCancel(true)
            .setContentIntent(openIntent)
            .build()
        notificationManager.notify(id, notif)
    }

    companion object {
        const val ACTION_START = "com.linkjet.app.ACTION_START"
        const val ACTION_STOP = "com.linkjet.app.ACTION_STOP"
        const val ACTION_CANCEL_TRANSFER = "com.linkjet.app.ACTION_CANCEL_TRANSFER"
        private const val CHANNEL_LISTENER = "linkjet_listener"
        private const val CHANNEL_ALERTS = "linkjet_alerts"
        private const val NOTIF_SERVICE_ID = 1001
        private const val NOTIF_PIN_ID = 1002
        private const val NOTIF_BATCH_ALERT_ID = 1003
        private const val NOTIF_TRANSFER_ID = 1004

        private val serviceGen = AtomicInteger(0)
        private val alertSeq = AtomicInteger(0)

        fun start(context: Context) {
            val intent = Intent(context, LinkJetForegroundService::class.java).apply {
                action = ACTION_START
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }

        fun stop(context: Context) {
            context.stopService(Intent(context, LinkJetForegroundService::class.java))
        }
    }
}
