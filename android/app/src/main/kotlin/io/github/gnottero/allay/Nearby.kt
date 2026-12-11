package io.github.gnottero.allay

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.util.Log
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.compose.LifecycleStartEffect
import kotlin.random.Random
import uniffi.allay_ffi.Seen
import uniffi.allay_ffi.seen

// Discovery works like AirDrop's: a receiver only answers, and a sender looks only
// while someone picks whom to send to. Android's own mDNS service does the network
// part, so the app holds no multicast lock.

private const val TYPE = "_allay._tcp"

/**
 * Announces this phone while Allay is on. What is announced comes from the core:
 * only paired devices can tell who it is, unless the phone is visible.
 */
class Announcer(context: Context) {
    private val nsd = context.getSystemService(NsdManager::class.java)
    private val executor = context.mainExecutor

    /** Random, like the computer's: the announcement does not carry the phone's name. */
    private val instance = "allay-%016x".format(Random.nextLong())
    private var registered: NsdManager.RegistrationListener? = null

    /** Replaces what is announced. Main thread only. */
    fun announce(entries: Map<String, String>) {
        stop()
        val info = NsdServiceInfo().apply {
            serviceName = instance
            serviceType = TYPE
            port = PORT.toInt()
            entries.forEach { (key, value) -> setAttribute(key, value) }
        }
        val listener = object : NsdManager.RegistrationListener {
            override fun onServiceRegistered(info: NsdServiceInfo) {
                Log.i("allay", "announced as ${info.serviceName}")
            }
            override fun onRegistrationFailed(info: NsdServiceInfo, code: Int) {
                Log.w("allay", "not announced: $code")
            }
            override fun onServiceUnregistered(info: NsdServiceInfo) {}
            override fun onUnregistrationFailed(info: NsdServiceInfo, code: Int) {}
        }
        try {
            nsd.registerService(info, NsdManager.PROTOCOL_DNS_SD, executor, listener)
            registered = listener
        } catch (refused: RuntimeException) {
            // Without the local network permission (Android 17), or an announcement too
            // long for mDNS. Receiving at a known address still works.
            Log.w("allay", "not announced: $refused")
        }
    }

    /** Takes the announcement back. Main thread only. */
    fun stop() {
        registered?.let { runCatching { nsd.unregisterService(it) } }
        registered = null
    }
}

/**
 * Devices announcing themselves, looked for only while the calling screen is on
 * display, as AirDrop looks only while the share sheet is open. Nothing is saved:
 * anyone on the network can repeat an announcement with another address.
 */
@Composable
fun rememberNearby(): List<Seen> {
    val context = LocalContext.current
    // By the announcement's name, which tells repeats and departures apart.
    var found by remember { mutableStateOf(mapOf<String, Seen>()) }
    LifecycleStartEffect(Unit) {
        val nsd = context.getSystemService(NsdManager::class.java)
        val executor = context.mainExecutor
        // Android 13 resolves one service at a time, so they wait their turn.
        // ponytail: one look per find; a computer that turns visible while the screen
        // is open shows after reopening. registerServiceInfoCallback (API 34) follows changes.
        val waiting = ArrayDeque<NsdServiceInfo>()
        var resolving = false
        var stopped = false

        fun next() {
            if (resolving || stopped) return
            val service = waiting.removeFirstOrNull() ?: return
            resolving = true
            @Suppress("DEPRECATION")
            nsd.resolveService(service, executor, object : NsdManager.ResolveListener {
                override fun onResolveFailed(info: NsdServiceInfo, code: Int) {
                    resolving = false
                    next()
                }

                override fun onServiceResolved(info: NsdServiceInfo) {
                    resolving = false
                    val entries = info.attributes.mapValues { (_, value) -> value?.decodeToString() ?: "" }
                    val who = runCatching { seen(context.state, entries) }.getOrNull()
                    if (who != null && !stopped) found = found + (info.serviceName to who)
                    next()
                }
            })
        }

        val listener = object : NsdManager.DiscoveryListener {
            override fun onDiscoveryStarted(type: String) {}
            override fun onDiscoveryStopped(type: String) {}
            override fun onStartDiscoveryFailed(type: String, code: Int) {
                Log.w("allay", "cannot look: $code")
            }
            override fun onStopDiscoveryFailed(type: String, code: Int) {}
            override fun onServiceFound(info: NsdServiceInfo) {
                waiting.add(info)
                next()
            }

            override fun onServiceLost(info: NsdServiceInfo) {
                found = found - info.serviceName
            }
        }
        val looking = try {
            nsd.discoverServices(TYPE, NsdManager.PROTOCOL_DNS_SD, null, executor, listener)
            true
        } catch (refused: RuntimeException) {
            // Without the local network permission (Android 17): the list stays empty.
            Log.w("allay", "cannot look: $refused")
            false
        }
        onStopOrDispose {
            stopped = true
            found = emptyMap()
            if (looking) runCatching { nsd.stopServiceDiscovery(listener) }
        }
    }
    return found.values.toList()
}
