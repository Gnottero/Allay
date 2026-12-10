package io.github.gnottero.allay

import android.Manifest
import android.app.Activity
import android.app.StatusBarManager
import android.content.ComponentName
import android.graphics.drawable.Icon
import android.os.Build
import android.os.Bundle
import android.view.WindowInsets
import android.widget.TextView
import uniffi.allay_ffi.coreVersion
import uniffi.allay_ffi.deviceFingerprint

/** The first screen: proof that the Rust core runs here. Replaced by #60. */
class MainActivity : Activity() {
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        val text = TextView(this).apply { textSize = 16f; setTextIsSelectable(true) }
        // Android 17 draws the app under the system bars.
        text.setOnApplyWindowInsetsListener { view, insets ->
            val bars = insets.getInsets(WindowInsets.Type.systemBars())
            view.setPadding(48, bars.top + 48, 48, bars.bottom + 48)
            insets
        }
        text.text = try {
            "Allay core ${coreVersion()}\n\nThis device's fingerprint:\n" +
                // Not filesDir: that one goes into cloud backups, and the key of this
                // device must not be restored on another.
                deviceFingerprint(noBackupFilesDir.path, Build.MODEL)
        } catch (error: Exception) {
            "The Rust core failed: $error"
        }
        setContentView(text)
        // Without it the "Allay is on" notification stays hidden. Asks only once.
        requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 0)
        // Android shows nothing if the tile is already there.
        getSystemService(StatusBarManager::class.java).requestAddTileService(
            ComponentName(this, Toggle::class.java), "Allay", Icon.createWithResource(this, R.drawable.mark),
            mainExecutor,
        ) {}
    }
}
