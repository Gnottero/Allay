package io.github.gnottero.allay

import android.Manifest
import android.app.StatusBarManager
import android.content.ComponentName
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.drawable.Icon
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Date
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.allay_ffi.AllayException
import uniffi.allay_ffi.HistoryEntry
import uniffi.allay_ffi.PairedDevice
import uniffi.allay_ffi.PhonePairing
import uniffi.allay_ffi.coreVersion
import uniffi.allay_ffi.devices
import uniffi.allay_ffi.deviceFingerprint
import uniffi.allay_ffi.forgetDevice
import uniffi.allay_ffi.history
import uniffi.allay_ffi.renameDevice

/** The settings screen: pairing, paired devices and history. Opened from the
 *  app icon and by long-pressing the tile. */
class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Android 17 draws under the system bars anyway; do the same everywhere.
        enableEdgeToEdge()
        setContent { AllayTheme { Screen() } }
        // Without it the "Allay is on" notification stays hidden. Asks only once.
        requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 0)
        // Android shows nothing if the tile is already there.
        getSystemService(StatusBarManager::class.java).requestAddTileService(
            ComponentName(this, Toggle::class.java), "Allay", Icon.createWithResource(this, R.drawable.mark),
            mainExecutor,
        ) {}
    }

    // The installer's "Open" after an update lands here, so Allay comes back on
    // even when the phone dropped the update broadcast. A foreground start is allowed.
    override fun onResume() {
        super.onResume()
        backOn()
    }
}

/** The phone's own colours, light or dark. */
@Composable
internal fun AllayTheme(content: @Composable () -> Unit) {
    val context = LocalContext.current
    val dark = isSystemInDarkTheme()
    MaterialTheme(if (dark) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context), content = content)
}

/** Not filesDir: that one goes into cloud backups, and the key of this device
 *  must not be restored on another. */
internal val Context.state: String get() = noBackupFilesDir.path

/** What computers will call this phone: the name the user gave it, if any. */
internal val Context.phoneName: String
    get() = Settings.Global.getString(contentResolver, Settings.Global.DEVICE_NAME) ?: Build.MODEL

internal fun Throwable.words(): String = (this as? AllayException.Failed)?.reason ?: toString()

/** A pairing in progress, as the screen shows it. */
private sealed interface Step {
    data object Connecting : Step
    data class Compare(val pairing: PhonePairing, val code: String) : Step
    data object Finishing : Step
}

@Composable
private fun Screen() {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var devices by remember { mutableStateOf(emptyList<PairedDevice>()) }
    var entries by remember { mutableStateOf(emptyList<HistoryEntry>()) }
    // Shown on the first frame: the smoke test looks for it.
    var me by remember {
        mutableStateOf(runCatching { "Allay core ${coreVersion()}" }.getOrElse { "The Rust core failed: ${it.words()}" })
    }
    var note by remember { mutableStateOf<String?>(null) }
    var address by remember { mutableStateOf("") }
    var step by remember { mutableStateOf<Step?>(null) }
    var chosen by remember { mutableStateOf<PairedDevice?>(null) }
    val asked by Notices.asked.collectAsState()
    // Looked for only while this screen is shown.
    val nearby = rememberNearby()

    fun reload() = scope.launch {
        try {
            withContext(Dispatchers.IO) {
                me = "Allay core ${coreVersion()}\nThis phone: " +
                    deviceFingerprint(context.state, context.phoneName).take(16)
                devices = devices(context.state)
                context.shareTargets(devices)
                entries = history(context.state)
            }
        } catch (error: Exception) {
            me = "The Rust core failed: ${error.words()}"
        }
    }

    // Runs `work` away from the main thread and shows what went wrong, if anything.
    fun act(work: suspend () -> String?) = scope.launch {
        note = try {
            withContext(Dispatchers.IO) { work() }
        } catch (error: Exception) {
            error.words()
        }
        reload()
    }

    fun pair() = scope.launch {
        step = Step.Connecting
        step = try {
            val pairing = withContext(Dispatchers.IO) {
                PhonePairing.connect(context.state, context.phoneName, address)
            }
            Step.Compare(pairing, pairing.code())
        } catch (error: Exception) {
            note = error.words()
            null
        }
    }

    fun answer(pairing: PhonePairing, yes: Boolean) = scope.launch {
        step = Step.Finishing
        act {
            try {
                "Paired with ${pairing.finish(yes)}".also { Reachable.receiver?.reload() }
            } finally {
                pairing.close()
            }
        }.join()
        step = null
    }

    // Android 17 lets an app reach the local network only with this permission.
    var granted by remember { mutableStateOf({}) }
    val askNetwork = rememberLauncherForActivityResult(RequestPermission()) { yes ->
        if (yes) granted() else note = "Pairing needs the Nearby devices permission. If Android no longer asks, allow it in the app's settings."
    }
    fun withNetwork(then: () -> Unit) {
        val needed = Build.VERSION.SDK_INT >= 37 && context.checkSelfPermission(
            Manifest.permission.ACCESS_LOCAL_NETWORK,
        ) != PackageManager.PERMISSION_GRANTED
        if (needed) {
            granted = then
            askNetwork.launch(Manifest.permission.ACCESS_LOCAL_NETWORK)
        } else {
            then()
        }
    }

    // Pairing started from a computer: the running service waits for it.
    fun waitForComputer() {
        val receiver = Reachable.receiver ?: return run { note = "Turn Allay on first, with its tile." }
        note = null
        receiver.pair()
    }
    fun answerComputer(yes: Boolean) {
        Reachable.receiver?.confirm(yes)
        Notices.asked.value = null
    }
    LaunchedEffect(asked) {
        (asked as? Asked.Ended)?.let {
            note = it.words
            Notices.asked.value = null
            reload()
        }
    }

    DisposableEffect(Unit) {
        reload()
        // Leaving the screen hangs up a pairing that is still waiting.
        onDispose {
            (step as? Step.Compare)?.pairing?.close()
            if (Notices.asked.value != null) answerComputer(false)
        }
    }

    Scaffold { padding ->
        LazyColumn(Modifier.padding(padding).padding(horizontal = 16.dp)) {
            item {
                Text("Allay", style = MaterialTheme.typography.headlineMedium, modifier = Modifier.padding(vertical = 16.dp))
                Text(me, style = MaterialTheme.typography.bodySmall)
                Heading("Pair with a computer")
                Text("Run allay pair on the computer, then type its address here.")
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        address, { address = it }, Modifier.weight(1f), label = { Text("Address") }, singleLine = true,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
                    )
                    if (step == null) {
                        Button({ withNetwork(::pair) }, enabled = address.isNotBlank()) { Text("Pair") }
                    } else {
                        CircularProgressIndicator()
                    }
                }
                Text("Or start pairing on the computer, while Allay is on:", Modifier.padding(top = 8.dp))
                Button({ withNetwork(::waitForComputer) }, enabled = step == null && asked == null) {
                    Text("Wait for a computer")
                }
                note?.let { Text(it, Modifier.padding(top = 8.dp), color = MaterialTheme.colorScheme.primary) }
                Heading("Paired devices")
                if (devices.isEmpty()) Text("None yet")
            }
            items(devices) { device ->
                val here = nearby.any { it.paired && it.fingerprint == device.fingerprint }
                ListItem(
                    { Text(device.name) },
                    Modifier.clickable { chosen = device },
                    supportingContent = { Text(device.fingerprint.take(16) + if (here) " · nearby" else "") },
                )
            }
            val strangers = nearby.filter { !it.paired }
            if (strangers.isNotEmpty()) {
                item { Heading("Visible nearby, not paired") }
                // A name and fingerprint anyone could claim: compare it when pairing.
                items(strangers) { seen ->
                    ListItem({ Text(seen.name) }, supportingContent = { Text("claims ${seen.fingerprint.take(16)}") })
                }
            }
            item {
                Heading("History")
                if (entries.isEmpty()) Text("Nothing sent or received yet")
            }
            items(entries) { entry ->
                val time = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT)
                    .format(Date(entry.time.toLong() * 1000))
                ListItem({ Text(entry.line) }, overlineContent = { Text(time) })
            }
        }
    }

    (step as? Step.Compare)?.let { (pairing, code) ->
        AlertDialog(
            onDismissRequest = {},
            title = { Text(code, style = MaterialTheme.typography.displaySmall) },
            text = { Text("Does the computer show the same code?") },
            confirmButton = { TextButton({ answer(pairing, true) }) { Text("Yes, pair") } },
            dismissButton = { TextButton({ answer(pairing, false) }) { Text("No") } },
        )
    }

    when (val now = asked) {
        is Asked.Waiting -> AlertDialog(
            onDismissRequest = {},
            title = { Text("Waiting for the computer") },
            text = {
                val addresses = now.addresses.ifEmpty { listOf("(this phone has no network address)") }
                Text("On the computer, run one of:\n" + addresses.joinToString("\n") { "allay pair $it" })
            },
            confirmButton = { TextButton({ answerComputer(false) }) { Text("Cancel") } },
        )
        is Asked.Compare -> AlertDialog(
            onDismissRequest = {},
            title = { Text(now.code, style = MaterialTheme.typography.displaySmall) },
            text = { Text("Does the computer show the same code?") },
            confirmButton = { TextButton({ answerComputer(true) }) { Text("Yes, pair") } },
            dismissButton = { TextButton({ answerComputer(false) }) { Text("No") } },
        )
        else -> {}
    }

    chosen?.let { device ->
        var name by remember(device) { mutableStateOf(device.name) }
        AlertDialog(
            onDismissRequest = { chosen = null },
            title = { Text(device.name) },
            text = {
                Column {
                    OutlinedTextField(name, { name = it }, label = { Text("Name") }, singleLine = true)
                    TextButton({
                        chosen = null
                        act {
                            forgetDevice(context.state, device.fingerprint)
                            // So that it no longer recognises this phone on the network.
                            Reachable.receiver?.reload()
                            "Removed ${device.name}"
                        }
                    }) { Text("Remove this device") }
                }
            },
            confirmButton = {
                TextButton({
                    chosen = null
                    act { "Renamed to ${renameDevice(context.state, device.fingerprint, name)}" }
                }) { Text("Rename") }
            },
            dismissButton = { TextButton({ chosen = null }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun Heading(text: String) = Text(
    text, Modifier.fillMaxWidth().padding(top = 24.dp, bottom = 8.dp),
    style = MaterialTheme.typography.titleMedium, color = MaterialTheme.colorScheme.primary,
)
