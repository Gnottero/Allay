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
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService

// How Allay stays reachable: docs/decisions/0010-android-reachability.md.

/** Whether the user wants Allay on. Read only at boot: what is running now is [Reachable.running]. */
private fun Context.wanted() = getSharedPreferences("allay", Context.MODE_PRIVATE)

/** Turns Allay on or off and remembers the choice for the next boot. */
fun Context.turn(on: Boolean) {
    val service = Intent(this, Reachable::class.java)
    if (on) startForegroundService(service) else stopService(service)
    wanted().edit().putBoolean("on", on).apply()
}

/** While this service runs, the phone is reachable. Receiving itself arrives with #61. */
class Reachable : Service() {
    companion object {
        /**
         * The truth, unlike the saved choice: after a force-stop the process is new,
         * so this is false again while the choice still says on.
         */
        var running = false
            private set
    }

    override fun onBind(intent: Intent?) = null

    override fun onCreate() {
        super.onCreate()
        running = true
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val channel = NotificationChannel("on", "Reachable", NotificationManager.IMPORTANCE_MIN)
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        val notification = Notification.Builder(this, "on")
            .setSmallIcon(R.drawable.mark)
            .setContentTitle("Allay is on")
            .setContentIntent(
                PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE),
            )
            .build()
        startForeground(1, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        TileService.requestListeningState(this, ComponentName(this, Toggle::class.java))
        return START_STICKY
    }

    override fun onDestroy() {
        running = false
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
        if (!context.wanted().getBoolean("on", false)) return
        try {
            context.turn(true)
        } catch (refused: IllegalStateException) {
            // Android may refuse a start from the background; the tile still works.
            android.util.Log.w("allay", "not turned back on: $refused")
        }
    }
}
