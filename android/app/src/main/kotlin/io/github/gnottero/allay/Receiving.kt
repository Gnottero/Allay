package io.github.gnottero.allay

import android.app.DownloadManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.media.MediaScannerConnection
import android.net.Uri
import kotlinx.coroutines.flow.MutableStateFlow
import uniffi.allay_ffi.Screen
import uniffi.allay_ffi.Status

/** Pairing started from a computer, as the settings screen shows it. */
sealed interface Asked {
    data class Waiting(val addresses: List<String>) : Asked
    data class Compare(val code: String) : Asked
    data class Ended(val words: String) : Asked
}

// Notification numbers: 1 is "Allay is on" (Reachable), 3 is "Sending" (Sending.kt),
// the rest below.
private const val PROGRESS = 2
private const val ASK = 1000
private const val TEXT = 2000
private const val TOLD = 3000

/** Allay's notification channels. A peer's words go only in bodies; titles are ours. */
internal fun Context.channels() = getSystemService(NotificationManager::class.java).createNotificationChannels(
    listOf(
        NotificationChannel("ask", "Requests from unpaired devices", NotificationManager.IMPORTANCE_HIGH),
        NotificationChannel("progress", "Transfers", NotificationManager.IMPORTANCE_LOW),
        NotificationChannel("text", "Received text", NotificationManager.IMPORTANCE_HIGH),
        NotificationChannel("told", "Results", NotificationManager.IMPORTANCE_DEFAULT),
    ),
)

/** The core's screen on the phone: notifications, and pairing for the settings screen. */
class Notices(
    private val context: Context,
    private val downloads: String,
    private val onStatus: (Status) -> Unit,
    private val onAnnounce: (Map<String, String>) -> Unit,
    private val onStopped: (String) -> Unit,
) : Screen {
    companion object {
        /** What the settings screen shows of a pairing started from a computer. */
        val asked = MutableStateFlow<Asked?>(null)
    }

    private val manager = context.getSystemService(NotificationManager::class.java)
    private var told = 0

    init {
        context.channels()
    }

    private fun note(channel: String, title: String, body: String) = Notification.Builder(context, channel)
        .setSmallIcon(R.drawable.mark)
        .setContentTitle(title)
        .setContentText(body)
        .setStyle(Notification.BigTextStyle().bigText(body))

    /** A button that reaches [Act], and so the running service. */
    private fun act(what: String, number: UInt, code: Int): PendingIntent = PendingIntent.getBroadcast(
        context, code, Intent(context, Act::class.java).setAction(what).putExtra("n", number.toInt()),
        PendingIntent.FLAG_IMMUTABLE,
    )

    override fun ask(request: UInt, body: String, seconds: ULong) {
        val id = ASK + request.toInt()
        val notification = note("ask", "Accept from an unpaired device?", body)
            .setTimeoutAfter(seconds.toLong() * 1000)
            // Letting someone in needs the unlock, as turning Allay on does.
            .addAction(Notification.Action.Builder(null, "Accept", act("accept", request, id)).setAuthenticationRequired(true).build())
            .addAction(Notification.Action.Builder(null, "Reject", act("reject", request, -id)).build())
            .setDeleteIntent(act("reject", request, -id))
            .build()
        manager.notify(id, notification)
    }

    override fun withdraw(request: UInt) = manager.cancel(ASK + request.toInt())

    override fun text(text: UInt, body: String, link: String?) {
        val id = TEXT + text.toInt()
        val builder = note("text", "Text received", body)
            .addAction(Notification.Action.Builder(null, "Copy", act("copy", text, id)).setAuthenticationRequired(true).build())
        link?.let {
            // The notification opens it: Android lets nothing else start an activity from here.
            val open = PendingIntent.getActivity(context, id, Intent(Intent.ACTION_VIEW, Uri.parse(it)), PendingIntent.FLAG_IMMUTABLE)
            builder.addAction(Notification.Action.Builder(null, "Open", open).build())
        }
        manager.notify(id, builder.build())
    }

    override fun forget(text: UInt) = manager.cancel(TEXT + text.toInt())

    override fun tell(summary: String, body: String) {
        val open = PendingIntent.getActivity(
            context, 0, Intent(DownloadManager.ACTION_VIEW_DOWNLOADS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val builder = note("told", summary, body).setAutoCancel(true)
        if (summary == "Files received") {
            builder.setContentIntent(open)
            // Files renamed into place are not indexed by themselves, so the
            // Files app would not list them. Scanning a folder covers what is in it.
            // ponytail: rescans all of Download; scan only the new items if that gets slow.
            MediaScannerConnection.scanFile(context, arrayOf(downloads), null, null)
        }
        manager.notify(TOLD + told++ % 100, builder.build())
    }

    override fun show(status: Status) {
        onStatus(status)
        val transfers = status.transfers
        if (transfers.isEmpty()) return manager.cancel(PROGRESS)
        val bytes = transfers.sumOf { it.bytes.toLong() }
        val total = transfers.sumOf { it.total.toLong() }.coerceAtLeast(1)
        val from = transfers.joinToString { it.peer }
        val percent = (bytes * 100 / total).toInt()
        val notification = note("progress", "Receiving", "From $from: $percent%")
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setProgress(100, percent, false)
            .build()
        manager.notify(PROGRESS, notification)
    }

    override fun copy(text: String) {
        val clipboard = context.getSystemService(ClipboardManager::class.java)
        context.mainExecutor.execute { clipboard.setPrimaryClip(ClipData.newPlainText("Allay", text)) }
    }

    override fun pairWaiting(addresses: List<String>) {
        asked.value = Asked.Waiting(addresses)
    }

    override fun pairCode(code: String) {
        asked.value = Asked.Compare(code)
    }

    override fun pairEnded(name: String?, error: String?) {
        asked.value = Asked.Ended(name?.let { "Paired with $it" } ?: error ?: "Not paired")
    }

    override fun stopped(reason: String) = onStopped(reason)

    override fun announce(properties: Map<String, String>) = onAnnounce(properties)
}

/** Buttons on Allay's notifications. */
class Act : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val receiver = Reachable.receiver ?: return
        val number = intent.getIntExtra("n", 0).toUInt()
        when (intent.action) {
            "accept" -> receiver.answer(number, true)
            "reject" -> receiver.answer(number, false)
            "copy" -> receiver.copy(number)
            "visible" -> receiver.visible(true)
            "hidden" -> receiver.visible(false)
        }
    }
}
