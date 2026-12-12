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
import android.os.Build
import android.os.IBinder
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

class LinkJetForegroundService : Service() {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private lateinit var connectivityManager: ConnectivityManager
    private lateinit var notificationManager: NotificationManager

    @Volatile
    private var activeNetwork: Network? = null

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
                (application as LinkJetApp).updateWifiNetwork(null, emptyList())
            }
        }
    }

    override fun onCreate() {
        super.onCreate()
        connectivityManager = getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        notificationManager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        createChannels()

        val openAppIntent = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE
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

        val wifiReq = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
            .build()
        connectivityManager.registerNetworkCallback(wifiReq, networkCallback)

        val app = application as LinkJetApp
        scope.launch(Dispatchers.IO) {
            try {
                app.engine.startListening()
                app.setListeningState(true)
            } catch (t: Throwable) {
                postAlertNotification(
                    NOTIF_ALERT_ID,
                    "LinkJet Listener Error",
                    t.message ?: "Failed to start listener",
                    highPriority = true
                )
            }
        }

        scope.launch {
            app.alerts.collect { event ->
                when (event) {
                    is FfiEngineEvent.PairingPinDisplay -> postAlertNotification(
                        NOTIF_PIN_ID,
                        "LinkJet Pairing PIN: ${event.pin}",
                        "Enter PIN ${event.pin} on ${event.peerName} to trust this device.",
                        highPriority = true
                    )

                    is FfiEngineEvent.DestinationNotConfigured -> postAlertNotification(
                        NOTIF_ALERT_ID,
                        "Select Save Folder",
                        "Tap to pick a destination folder for incoming LinkJet files.",
                        highPriority = true
                    )

                    is FfiEngineEvent.FileCommitted -> if (!event.outgoing) {
                        postAlertNotification(
                            NOTIF_ALERT_ID,
                            "Received ${event.fileName}",
                            "Saved to ${event.finalPath}",
                            highPriority = false
                        )
                    }

                    is FfiEngineEvent.TransferCancelled -> postAlertNotification(
                        NOTIF_ALERT_ID,
                        "LinkJet Transfer Cancelled",
                        "Transfer was cancelled.",
                        highPriority = false
                    )

                    is FfiEngineEvent.TransferError -> postAlertNotification(
                        NOTIF_ALERT_ID,
                        "LinkJet Transfer Error",
                        event.message,
                        highPriority = true
                    )

                    else -> {}
                }
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopSelf()
            return START_NOT_STICKY
        }
        (application as LinkJetApp).engine.triggerDiscovery()
        return START_STICKY
    }

    override fun onDestroy() {
        try {
            connectivityManager.unregisterNetworkCallback(networkCallback)
        } catch (_: Throwable) {
        }
        val app = application as LinkJetApp
        scope.launch(Dispatchers.IO) {
            app.engine.stopListening()
            app.setListeningState(false)
            scope.cancel()
        }
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun extractProbeIps(lp: LinkProperties?): List<String> {
        if (lp == null) return emptyList()
        val ips = mutableListOf<String>()
        for (route in lp.routes) {
            val gw = route.gateway
            if (gw is Inet4Address && !gw.isAnyLocalAddress && !gw.isLoopbackAddress) {
                gw.hostAddress?.let { ips.add(it) }
            }
        }
        return ips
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

    private fun postAlertNotification(
        id: Int,
        title: String,
        body: String,
        highPriority: Boolean
    ) {
        val openIntent = PendingIntent.getActivity(
            this,
            id,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val notif = NotificationCompat.Builder(this, CHANNEL_ALERTS)
            .setSmallIcon(R.drawable.ic_stat_linkjet)
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setPriority(if (highPriority) NotificationCompat.PRIORITY_HIGH else NotificationCompat.PRIORITY_DEFAULT)
            .setAutoCancel(true)
            .setContentIntent(openIntent)
            .build()
        notificationManager.notify(id, notif)
    }

    companion object {
        const val ACTION_START = "com.linkjet.app.ACTION_START"
        const val ACTION_STOP = "com.linkjet.app.ACTION_STOP"
        private const val CHANNEL_LISTENER = "linkjet_listener"
        private const val CHANNEL_ALERTS = "linkjet_alerts"
        private const val NOTIF_SERVICE_ID = 1001
        private const val NOTIF_PIN_ID = 1002
        private const val NOTIF_ALERT_ID = 1003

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
