package io.github.gnottero.allay

import android.app.Notification
import android.app.NotificationManager
import android.app.Service
import android.content.ClipData
import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.content.pm.ShortcutInfo
import android.content.pm.ShortcutManager
import android.graphics.drawable.Icon
import android.net.Uri
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import android.system.Os
import android.system.OsConstants
import android.util.Log
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import java.io.File
import java.io.FileInputStream
import java.math.BigInteger
import java.security.SecureRandom
import kotlin.concurrent.thread
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.allay_ffi.AllayException
import uniffi.allay_ffi.PairedDevice
import uniffi.allay_ffi.PhoneSend
import uniffi.allay_ffi.Report
import uniffi.allay_ffi.SendScreen
import uniffi.allay_ffi.Shared
import uniffi.allay_ffi.devices

// Sending from the share sheet. Allay need not be on: the send runs in its own
// service, which stops when it is over.

private const val SENDING = 3
private const val SENT = 4000

/** The category of the direct share targets, as in res/xml/shortcuts.xml. */
private const val SHARE = "io.github.gnottero.allay.SHARE"

/**
 * The direct share targets' IDs, each mapped to a device's fingerprint. Random and
 * known only to Allay: [Share] is open to every app, and an ID another app could
 * guess, such as the fingerprint, would let it send without the user's tap.
 */
private fun Context.targets() = getSharedPreferences("share-targets", Context.MODE_PRIVATE)

/** One direct share target per paired device. */
fun Context.shareTargets(devices: List<PairedDevice>) {
    val manager = getSystemService(ShortcutManager::class.java)
    val known = targets().all.entries.associate { (id, print) -> print as String to id }
    val ids = devices.take(manager.maxShortcutCountPerActivity).associate { device ->
        // The same ID as before, so that Android keeps ranking the target.
        device to (known[device.fingerprint] ?: "%032x".format(BigInteger(128, SecureRandom())))
    }
    val editor = targets().edit().clear()
    ids.forEach { (device, id) -> editor.putString(id, device.fingerprint) }
    editor.commit()
    val shortcuts = ids.map { (device, id) ->
        ShortcutInfo.Builder(this, id)
            .setShortLabel(device.name)
            .setIcon(Icon.createWithResource(this, R.drawable.mark))
            .setCategories(setOf(SHARE))
            // Required; also what a launcher's long-press opens.
            .setIntent(Intent(this, MainActivity::class.java).setAction(Intent.ACTION_MAIN))
            .build()
    }
    // Android limits how often an app in the background changes them.
    if (!manager.setDynamicShortcuts(shortcuts)) Log.w("allay", "share targets not updated")
}

/** What another app shares: content URIs, or else text. */
private fun Intent.shared(): Pair<List<Uri>, String?> {
    val uris = if (action == Intent.ACTION_SEND_MULTIPLE) {
        getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
    } else {
        listOfNotNull(getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java))
    }
    // Only content URIs: a file:// URI would let any app read Allay's own files,
    // the key included, through Allay.
    val content = uris.filter { it.scheme == ContentResolver.SCHEME_CONTENT }
    val text = getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()?.takeIf { content.isEmpty() }
    return content to text
}

/** The share sheet's target. Asks whom to send to, unless a direct share target said so. */
class Share : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // A direct share target sends at once; any other ID asks, like no ID.
        val target = intent.getStringExtra(Intent.EXTRA_SHORTCUT_ID)?.let { targets().getString(it, null) }
        if (target != null) return send(listOf(target))
        setContent { AllayTheme { Pick(::send, ::finish) } }
    }

    private fun send(to: List<String>) {
        val (uris, text) = intent.shared()
        if (uris.isNotEmpty() || text != null) {
            val service = Intent(this, Sending::class.java)
                .putExtra("to", to.toTypedArray())
                .putExtra("text", text)
            uris.firstOrNull()?.let { first ->
                // Lets the service read them after this activity is gone.
                service.clipData = ClipData.newRawUri(null, first).apply {
                    uris.drop(1).forEach { addItem(ClipData.Item(it)) }
                }
                service.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            startForegroundService(service)
        }
        finish()
    }
}

@Composable
private fun Pick(send: (List<String>) -> Unit, cancel: () -> Unit) {
    val context = LocalContext.current
    var devices by remember { mutableStateOf<List<PairedDevice>?>(null) }
    var chosen by remember { mutableStateOf(emptySet<String>()) }
    LaunchedEffect(Unit) {
        val paired = withContext(Dispatchers.IO) {
            runCatching { devices(context.state) }.getOrDefault(emptyList()).also { context.shareTargets(it) }
        }
        devices = paired
        if (paired.size == 1) chosen = setOf(paired[0].fingerprint)
    }
    fun flip(device: PairedDevice) {
        chosen = if (device.fingerprint in chosen) chosen - device.fingerprint else chosen + device.fingerprint
    }
    AlertDialog(
        onDismissRequest = cancel,
        title = { Text("Send with Allay") },
        text = {
            val paired = devices
            when {
                paired == null -> CircularProgressIndicator()
                paired.isEmpty() -> Text("No paired devices yet. Open Allay to pair with a computer.")
                else -> Column(Modifier.verticalScroll(rememberScrollState())) {
                    paired.forEach { device ->
                        Row(Modifier.fillMaxWidth().clickable { flip(device) }, verticalAlignment = Alignment.CenterVertically) {
                            Checkbox(device.fingerprint in chosen, { flip(device) })
                            Text(device.name)
                        }
                    }
                }
            }
        },
        confirmButton = { TextButton({ send(chosen.toList()) }, enabled = chosen.isNotEmpty()) { Text("Send") } },
        dismissButton = { TextButton(cancel) { Text("Cancel") } },
    )
}

/** Runs each send handed over by [Share], then stops. */
class Sending : Service() {
    /** Sends not over yet. Main thread only. */
    private var sends = 0

    /** Bytes sent and their total, by receiver, for the notification. Main thread only. */
    private val progress = mutableMapOf<String, Pair<Long, Long>>()

    override fun onBind(intent: Intent?) = null

    private fun notice(): Notification {
        val bytes = progress.values.sumOf { it.first }
        val total = progress.values.sumOf { it.second }.coerceAtLeast(1)
        val percent = (bytes * 100 / total).toInt()
        val to = progress.keys.joinToString().ifEmpty { "…" }
        return Notification.Builder(this, "progress")
            .setSmallIcon(R.drawable.mark)
            .setContentTitle("Sending")
            .setContentText("To $to: $percent%")
            .setOnlyAlertOnce(true)
            .setProgress(100, percent, progress.isEmpty())
            .build()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        channels()
        startForeground(SENDING, notice(), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        if (intent == null) {
            if (sends == 0) stopSelf()
            return START_NOT_STICKY
        }
        sends++
        thread(name = "allay-send") {
            val report = send(intent)
            mainExecutor.execute {
                tell(report, startId)
                if (--sends == 0) {
                    progress.clear()
                    stopSelf()
                }
            }
        }
        return START_NOT_STICKY
    }

    private fun tell(report: Report, number: Int) {
        val title = when {
            report.failed.isEmpty() -> "Sent"
            report.sent.isEmpty() -> "Not sent"
            else -> "Sent, but not to all"
        }
        val body = (report.sent + report.failed).joinToString("\n")
        val note = Notification.Builder(this, "told")
            .setSmallIcon(R.drawable.mark)
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(Notification.BigTextStyle().bigText(body))
            .setAutoCancel(true)
            .build()
        getSystemService(NotificationManager::class.java).notify(SENT + number % 100, note)
    }

    /** One send, on its own thread. */
    private fun send(intent: Intent): Report {
        val to = intent.getStringArrayExtra("to").orEmpty().toList()
        val text = intent.getStringExtra("text")
        val clip = intent.clipData
        val uris = (0 until (clip?.itemCount ?: 0)).mapNotNull { clip?.getItemAt(it)?.uri }
        val opened = mutableListOf<ParcelFileDescriptor>()
        val copies = mutableListOf<File>()
        val sending = PhoneSend()
        // Looks on the main thread, where the search keeps its state.
        var stop: () -> Unit = {}
        mainExecutor.execute {
            stop = look(this, found = { sending.found(it.entries, it.addresses) }, lost = {})
        }
        val screen = object : SendScreen {
            override fun progress(to: String, bytes: ULong, total: ULong) = mainExecutor.execute {
                progress[to] = bytes.toLong() to total.toLong()
                getSystemService(NotificationManager::class.java).notify(SENDING, notice())
            }
        }
        return try {
            val names = mutableSetOf<String>()
            val files = uris.map { readable(it, unique(nameOf(it), names), opened, copies) }
            sending.send(state, phoneName, to, files, text, screen)
        } catch (error: AllayException) {
            Report(emptyList(), listOf(error.words()))
        } catch (error: Exception) {
            // Opening or copying what was shared.
            Report(emptyList(), listOf("Cannot read what was shared: ${error.message ?: error}"))
        } finally {
            // On the main thread, after any announcement already on its way there.
            mainExecutor.execute {
                stop()
                sending.close()
            }
            opened.forEach { runCatching { it.close() } }
            copies.forEach { it.delete() }
        }
    }

    private fun nameOf(uri: Uri): String {
        val shown = runCatching {
            contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
                if (it.moveToFirst()) it.getString(0) else null
            }
        }.getOrNull()
        return (shown ?: uri.lastPathSegment ?: "").replace('/', '_').ifBlank { "shared" }
    }

    /** The receiver refuses two items with one name: "photo.jpg" twice becomes "photo (2).jpg". */
    private fun unique(name: String, taken: MutableSet<String>): String {
        var candidate = name
        var count = 2
        while (!taken.add(candidate)) {
            val dot = name.lastIndexOf('.').takeIf { it > 0 } ?: name.length
            candidate = "${name.take(dot)} ($count)${name.drop(dot)}"
            count++
        }
        return candidate
    }

    /**
     * Where the core can read a shared item: its descriptor, if it is a file the
     * core can open again; else a copy in the cache, deleted after the send.
     */
    private fun readable(uri: Uri, name: String, opened: MutableList<ParcelFileDescriptor>, copies: MutableList<File>): Shared {
        val descriptor = contentResolver.openFileDescriptor(uri, "r") ?: error("cannot read $name")
        opened += descriptor
        val path = "/proc/self/fd/${descriptor.fd}"
        val stat = Os.fstat(descriptor.fileDescriptor)
        val file = OsConstants.S_ISREG(stat.st_mode)
        // Android may refuse to open again a file that belongs to another app.
        if (file && runCatching { FileInputStream(path).close() }.isSuccess) return Shared(path, name)
        // Streamed through a pipe, or not ours to open: copied, so it is read once.
        Log.i("allay", "copying a shared item before sending (regular file: $file)")
        val copy = File.createTempFile("send", null, cacheDir)
        copies += copy
        FileInputStream(descriptor.fileDescriptor).use { input -> copy.outputStream().use { input.copyTo(it) } }
        // The same time as the original, so that a cut send can resume.
        if (file) copy.setLastModified(stat.st_mtime * 1000)
        return Shared(copy.path, name)
    }
}
