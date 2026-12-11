package io.github.gnottero.allay

import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Environment
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import android.util.Log
import uniffi.allay_ffi.AllayException
import uniffi.allay_ffi.Receiver

// How Allay stays reachable: docs/decisions/0010-android-reachability.md.

/** Whether the user wants Allay on. Read only by [backOn]: what is running now is [Reachable.running]. */
private fun Context.wanted() = getSharedPreferences("allay", Context.MODE_PRIVATE)

/** Turns Allay on or off and remembers the choice for the next boot. */
fun Context.turn(on: Boolean) {
    val service = Intent(this, Reachable::class.java)
    if (on) startForegroundService(service) else stopService(service)
    wanted().edit().putBoolean("on", on).apply()
}

/**
 * Turns Allay back on if the user left it on but it is not running: after a
 * reboot, an update, or a force-stop. Some phones drop the update broadcast (#77),
 * so the settings screen calls this too.
 */
fun Context.backOn() {
    if (wanted().getBoolean("on", false) && !Reachable.running) turn(true)
}

/** allay_net::DEFAULT_PORT, the port computers try. */
internal const val PORT: UShort = 47657u

/** While this service runs, the phone is reachable: the core listens and receives into Download. */
class Reachable : Service() {
    companion object {
        /**
         * The truth, unlike the saved choice: after a force-stop the process is new,
         * so this is false again while the choice still says on.
         */
        var running = false
            private set

        /** The core's receiving service, while this one runs. */
        @Volatile
        var receiver: Receiver? = null
            private set
    }

    /** Whether unpaired devices may ask, as the notification last said. */
    private var visible = false

    /** The phone on the network, while the core runs. */
    private val announcer by lazy { Announcer(this) }

    /** Set once this service is stopped, for calls still on their way from the core. */
    private var gone = false

    override fun onBind(intent: Intent?) = null

    override fun onCreate() {
        super.onCreate()
        running = true
    }

    /** The silent "Allay is on", with the button that lets unpaired devices ask. */
    private fun onNotice(): Notification {
        val (label, action) = if (visible) "Hide" to "hidden" else "Visible for 10 minutes" to "visible"
        val button = PendingIntent.getBroadcast(
            this, 0, Intent(this, Act::class.java).setAction(action), PendingIntent.FLAG_IMMUTABLE,
        )
        return Notification.Builder(this, "on")
            .setSmallIcon(R.drawable.mark)
            .setContentTitle(if (visible) "Allay is on, visible to everyone" else "Allay is on")
            .setContentIntent(
                PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE),
            )
            // Becoming visible needs the unlock; hiding does not.
            .addAction(Notification.Action.Builder(null, label, button).setAuthenticationRequired(!visible).build())
            .build()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val channel = NotificationChannel("on", "Reachable", NotificationManager.IMPORTANCE_MIN)
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        startForeground(1, onNotice(), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        if (receiver == null && !listen()) {
            stopSelf()
            return START_NOT_STICKY
        }
        TileService.requestListeningState(this, ComponentName(this, Toggle::class.java))
        return START_STICKY
    }

    /** Starts the core. False, after telling the user why, if it cannot. */
    private fun listen(): Boolean {
        @Suppress("DEPRECATION") // Plain paths still work in Download, which the core needs.
        val downloads = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
        val notices = Notices(
            this,
            downloads.path,
            onStatus = { status ->
                val now = status.visibleFor != null
                if (now != visible) {
                    visible = now
                    getSystemService(NotificationManager::class.java).notify(1, onNotice())
                }
            },
            // From the core's thread. Not after the service is gone: it took the announcement back.
            onAnnounce = { entries -> mainExecutor.execute { if (!gone) announcer.announce(entries) } },
            onStopped = { reason ->
                Log.w("allay", "the service stopped: $reason")
                mainExecutor.execute { stopSelf() }
            },
        )
        return try {
            downloads.mkdirs()
            receiver = Receiver.start(state, phoneName, downloads.path, PORT, notices)
            true
        } catch (error: AllayException) {
            notices.tell("Allay could not turn on", error.words())
            false
        }
    }

    override fun onDestroy() {
        // Returns once the port is free, so that turning on again can use it.
        receiver?.stop()
        receiver = null
        running = false
        gone = true
        announcer.stop()
        TileService.requestListeningState(this, ComponentName(this, Toggle::class.java))
        super.onDestroy()
    }
}

/** The Quick Settings tile. Long-pressing it opens [MainActivity]. */
class Toggle : TileService() {
    override fun onStartListening() = show()

    override fun onClick() {
        if (Reachable.running) {
            turn(false)
            show(false) // The service stops a moment later, so not show().
        } else if (isLocked) {
            // Turning on makes the phone reachable, so it asks for the unlock first.
            unlockAndRun(::switchOn)
        } else {
            switchOn()
        }
    }

    /** Android refuses a foreground service started from the tile itself, so an activity starts it. */
    private fun switchOn() {
        val intent = Intent(this, SwitchOn::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (Build.VERSION.SDK_INT >= 34) {
            startActivityAndCollapse(PendingIntent.getActivity(this, 0, intent, PendingIntent.FLAG_IMMUTABLE))
        } else {
            @Suppress("DEPRECATION")
            startActivityAndCollapse(intent)
        }
    }

    private fun show(on: Boolean = Reachable.running) {
        val tile = qsTile ?: return
        tile.state = if (on) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
        tile.updateTile()
    }
}

/** Invisible: starts the service from the foreground, then leaves. */
class SwitchOn : Activity() {
    override fun onResume() {
        super.onResume()
        turn(true)
        finish()
    }
}

/** Turns Allay back on after a reboot, or after an update, if the user left it on. */
class Boot : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        try {
            context.backOn()
        } catch (refused: IllegalStateException) {
            // Android may refuse a start from the background; the tile still works.
            android.util.Log.w("allay", "not turned back on: $refused")
        }
    }
}
