package si.goat.mobile.features.settings.machines

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.NetworkInterface
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.conflate
import org.json.JSONObject
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.optNullableString
import si.goat.mobile.core.transport.SupervisorHostState

/** The five classes of a machine's direct connection (packages/goat2-client/src/directDiagnosis.ts). */
enum class DirectDiagnosisKind { DIRECT, RELAY_ONLY, TAILNET_UNREACHABLE, AUTH_MISMATCH, OFFLINE }

enum class DirectDiagnosisReason {
    DIRECT,
    NO_CANDIDATES,
    HOST_OFF,
    PHONE_TAILNET_OFF,
    RELAY_FIRST,
    MACHINE_SILENT,
    NOT_LISTED,
    NOT_ADMITTED,
    GOAT_NOT_RUNNING,
    PHONE_OFFLINE,
    MACHINE_OFFLINE,
    MACHINE_UNREACHABLE,
}

data class DirectDiagnosis(val kind: DirectDiagnosisKind, val reason: DirectDiagnosisReason)

/** How the last failed attempt ended (apps/mobile/src/connection/penPaths.ts `penFailureOf`). */
enum class DirectFailure { NOT_LISTED, NOT_ADMITTED, UNREGISTERED, NODE_OFFLINE, UNREACHABLE, BUSY, OVER_CAP, OTHER }

enum class DirectPath { DIRECT, RELAY }

/** Why a machine has no direct path (apps/mobile/src/connection/zeroDirectCause.ts). [code] is the line shown for support. */
enum class ZeroDirectCause(val code: String) {
    LAN_MODE_OFF("lan_mode_off"),
    PERMISSION_DENIED("permission_denied"),
    MDNS_NOT_FOUND("mdns_not_found"),
    TIMEOUT("timeout"),
}

/** What this phone's LAN discovery saw of one machine. The Android app has none yet, so it passes null. */
data class LanDiscoverySighting(
    val permission: String = "",
    val lastResult: String = "",
    val browsing: Boolean = false,
    val advertised: Boolean = false,
    val resolved: Boolean = false,
)

data class DirectDiagnosisInput(
    /** Null while unknown. */
    val deviceOnline: Boolean?,
    val connected: Boolean,
    /** The live session's path. Null while unknown or not connected. */
    val path: DirectPath?,
    val candidates: List<String>,
    /** Whether this phone holds a Tailscale address. Null while unknown. */
    val phoneTailnet: Boolean?,
    val hostMode: EnvironmentDirectMode?,
    val failure: DirectFailure?,
)

private val TAILNET_IPV4 = Regex("""^100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7])\.\d{1,3}\.\d{1,3}(:\d+)?$""")
private const val TAILNET_IPV6_PREFIX = "fd7a:115c:a1e0:"

internal fun isTailnetCandidate(candidate: String): Boolean {
    val value = candidate.trim().lowercase().removePrefix("[")
    val host = value.substringBefore("]").let { if (it.count { c -> c == ':' } == 1) it.substringBefore(':') else it }
    return TAILNET_IPV4.matches(value) || host.startsWith(TAILNET_IPV6_PREFIX) || host.trimEnd('.').endsWith(".ts.net")
}

/** The class and its reason, or null when the phone cannot tell yet. */
fun diagnoseDirect(input: DirectDiagnosisInput): DirectDiagnosis? {
    if (input.deviceOnline == false) return DirectDiagnosis(DirectDiagnosisKind.OFFLINE, DirectDiagnosisReason.PHONE_OFFLINE)
    val tailnet = input.candidates.any(::isTailnetCandidate)
    val onlyTailnet = tailnet && input.candidates.all(::isTailnetCandidate)
    if (input.connected) {
        return when {
            input.path == DirectPath.DIRECT -> DirectDiagnosis(DirectDiagnosisKind.DIRECT, DirectDiagnosisReason.DIRECT)
            input.path == null -> null
            input.candidates.isEmpty() -> relayOnly(DirectDiagnosisReason.NO_CANDIDATES)
            input.hostMode == EnvironmentDirectMode.OFF -> relayOnly(DirectDiagnosisReason.HOST_OFF)
            onlyTailnet && input.phoneTailnet == false -> relayOnly(DirectDiagnosisReason.PHONE_TAILNET_OFF)
            else -> relayOnly(DirectDiagnosisReason.RELAY_FIRST)
        }
    }
    return when (input.failure) {
        null, DirectFailure.BUSY, DirectFailure.OVER_CAP, DirectFailure.OTHER -> null
        DirectFailure.NOT_LISTED -> DirectDiagnosis(DirectDiagnosisKind.AUTH_MISMATCH, DirectDiagnosisReason.NOT_LISTED)
        DirectFailure.NOT_ADMITTED -> DirectDiagnosis(DirectDiagnosisKind.AUTH_MISMATCH, DirectDiagnosisReason.NOT_ADMITTED)
        DirectFailure.UNREGISTERED -> DirectDiagnosis(DirectDiagnosisKind.OFFLINE, DirectDiagnosisReason.GOAT_NOT_RUNNING)
        // The relay's own answer: the machine is not connected to it, whatever the direct addresses did.
        DirectFailure.NODE_OFFLINE -> DirectDiagnosis(DirectDiagnosisKind.OFFLINE, DirectDiagnosisReason.MACHINE_OFFLINE)
        DirectFailure.UNREACHABLE -> when {
            !tailnet -> DirectDiagnosis(DirectDiagnosisKind.OFFLINE, DirectDiagnosisReason.MACHINE_UNREACHABLE)
            onlyTailnet && input.phoneTailnet == false ->
                DirectDiagnosis(DirectDiagnosisKind.TAILNET_UNREACHABLE, DirectDiagnosisReason.PHONE_TAILNET_OFF)
            else -> DirectDiagnosis(DirectDiagnosisKind.TAILNET_UNREACHABLE, DirectDiagnosisReason.MACHINE_SILENT)
        }
    }
}

private fun relayOnly(reason: DirectDiagnosisReason) = DirectDiagnosis(DirectDiagnosisKind.RELAY_ONLY, reason)

fun zeroDirectCause(path: DirectPath?, hostMode: EnvironmentDirectMode?, lan: LanDiscoverySighting?): ZeroDirectCause? = when {
    path == DirectPath.DIRECT -> null
    // The computer listens on its tailnet only, or not at all, so nothing on the LAN can answer.
    hostMode == EnvironmentDirectMode.OFF || hostMode == EnvironmentDirectMode.TAILNET -> ZeroDirectCause.LAN_MODE_OFF
    lan == null -> null
    lan.permission == "denied" || lan.lastResult == "denied" -> ZeroDirectCause.PERMISSION_DENIED
    lan.lastResult == "timeout" || lan.lastResult == "unusable" -> ZeroDirectCause.TIMEOUT
    lan.permission == "granted" && !lan.browsing && !lan.advertised && !lan.resolved -> ZeroDirectCause.MDNS_NOT_FOUND
    else -> null
}

private val NETWORK_FAILURE = Regex(
    "no direct path answered|deadline exceeded|i/o timeout|timed out|connection refused|no route to host|" +
        "network is unreachable|connection reset|dial tcp|relay: no relays|stalled_connecting|pending_dial_timeout|" +
        "^timeout$|transport_closed|closed 4408",
    RegexOption.IGNORE_CASE,
)

/** Reads the error the reconnect supervisor kept. [refused] is a machine that turned this phone away without a reason (4401). */
internal fun directFailureOf(message: String?, refused: Boolean = false): DirectFailure? {
    val text = message?.trim().orEmpty()
    return when {
        // The reconnect supervisor keeps the relay's bare refusal word, and pairing keeps the coded text.
        "ERR_PEN_UNLISTED" in text || text == "unlisted" -> DirectFailure.NOT_LISTED
        "ERR_PEN_UNREGISTERED" in text || text == "unregistered" -> DirectFailure.UNREGISTERED
        refused || "ERR_PEN_REFUSED" in text || "4401" in text -> DirectFailure.NOT_ADMITTED
        "ERR_PEN_OVER_CAP" in text || "4430" in text -> DirectFailure.OVER_CAP
        "4404" in text -> DirectFailure.NODE_OFFLINE
        "4429" in text -> DirectFailure.BUSY
        text.isEmpty() -> null
        NETWORK_FAILURE.containsMatchIn(text) -> DirectFailure.UNREACHABLE
        else -> DirectFailure.OTHER
    }
}

/**
 * [removed] is a pairing the app marked as ended, which it does only when the machine no longer lists this phone.
 * [remembered] is the reason of the attempt before, because a redial in progress has none of its own.
 */
internal fun directFailureOf(state: SupervisorHostState, removed: Boolean, remembered: String? = null): DirectFailure? =
    if (removed) DirectFailure.NOT_LISTED else directFailureOf(state.failureText() ?: remembered)

internal fun SupervisorHostState.failureText(): String? = when (this) {
    is SupervisorHostState.Backoff -> lastError
    is SupervisorHostState.CircuitOpen -> reason
    else -> null
}?.takeIf { it.isNotBlank() }

/** The notes beside the computer's direct mode (packages/goat2-client/src/directMode.ts `directModeNotes`). */
sealed interface DirectModeNote {
    data object RelayOnly : DirectModeNote
    data object Relayless : DirectModeNote
    data object Leased : DirectModeNote
    data class Failed(val message: String) : DirectModeNote
    data class Listening(val address: String) : DirectModeNote
}

/** `host_status.lanConnections` (crates/goat2-contracts/src/settings.rs LanConnectionsStatus). */
data class HostLanConnections(
    val setting: Boolean? = null,
    val mode: EnvironmentDirectMode? = null,
    val leased: Boolean = false,
    val relayless: Boolean = false,
    val relayOnly: Boolean = false,
    val direct: String? = null,
    val directError: String? = null,
) {
    val effectiveMode: EnvironmentDirectMode?
        get() = when {
            relayOnly -> if (mode == EnvironmentDirectMode.TAILNET) mode else EnvironmentDirectMode.OFF
            mode != null -> mode
            setting == null -> null
            setting -> EnvironmentDirectMode.LAN_AND_TAILNET
            else -> EnvironmentDirectMode.OFF
        }

    val listenerAddress: String? get() = direct?.trim()?.takeUnless { it.isEmpty() || it == "off" || it == "failed" }

    fun notes(): List<DirectModeNote> {
        val current = effectiveMode ?: return emptyList()
        val address = listenerAddress
        val failed = DirectModeNote.Failed(directError.orEmpty()).takeIf { direct == "failed" }
        if (relayOnly) {
            val listener = if (current == EnvironmentDirectMode.TAILNET) failed ?: address?.let(DirectModeNote::Listening) else null
            return listOfNotNull(DirectModeNote.RelayOnly, listener)
        }
        val off = current == EnvironmentDirectMode.OFF
        return listOfNotNull(
            DirectModeNote.Relayless.takeIf { !off && relayless },
            DirectModeNote.Leased.takeIf { current != EnvironmentDirectMode.LAN_AND_TAILNET && leased },
            failed ?: address?.takeIf { !off || leased }?.let(DirectModeNote::Listening),
        )
    }

    companion object {
        fun parse(raw: JSONObject?): HostLanConnections? {
            if (raw == null || raw.opt("enabled") !is Boolean) return null
            return HostLanConnections(
                setting = raw.opt("setting") as? Boolean,
                mode = directModeFromWire(raw.optNullableString("mode")),
                leased = raw.optBoolean("leased", false),
                relayless = raw.optNullableString("reason") == "relayless",
                relayOnly = raw.optBoolean("relayOnly", false),
                direct = raw.optNullableString("direct"),
                directError = raw.optNullableString("directError"),
            )
        }
    }
}

internal fun directModeFromWire(raw: String?): EnvironmentDirectMode? = when (raw?.trim()?.lowercase()) {
    "off" -> EnvironmentDirectMode.OFF
    "tailnet" -> EnvironmentDirectMode.TAILNET
    "lan" -> EnvironmentDirectMode.LAN_AND_TAILNET
    else -> null
}

/**
 * The latest `lanConnections` of each computer. A computer sends host_status when the phone connects, long before the
 * machine page opens, so the settings service attaches this store when the client is created.
 */
internal object HostLanConnectionsStore {
    private val latest = ConcurrentHashMap<String, HostLanConnections>()
    private val listener: (String, JSONObject) -> Unit = { environmentId, frame ->
        // A frame about another machine says nothing about the computer that relayed it.
        if (frame.optString("type") == "host_status" && frame.isNull("machine")) {
            val parsed = HostLanConnections.parse(frame.optJSONObject("lanConnections"))
            if (parsed == null) latest.remove(environmentId) else latest[environmentId] = parsed
        }
    }

    /** The bus keeps one copy of the same listener, so every client may attach. */
    fun attach() {
        HostLiveFeatureFrameBus.register(listener)
    }

    fun current(environmentId: String): HostLanConnections? = latest[environmentId]
}

/** What Android says about this phone's own network. */
internal object PhoneNetworkProbe {
    fun isOnline(context: Context?): Boolean? = context?.let { ctx ->
        runCatching { ctx.getSystemService(ConnectivityManager::class.java)?.let { it.activeNetwork != null } }.getOrNull()
    }

    /** Whether the phone has a network, each time Android reports another one or none. */
    fun changes(context: Context?): Flow<Boolean> = callbackFlow {
        val manager = runCatching { context?.getSystemService(ConnectivityManager::class.java) }.getOrNull()
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) { trySend(true) }
            override fun onLost(network: Network) { trySend(false) }
        }
        val isRegistered = runCatching { manager?.registerDefaultNetworkCallback(callback) }.getOrNull() != null
        awaitClose { if (isRegistered) runCatching { manager?.unregisterNetworkCallback(callback) } }
    }.conflate()

    fun hasTailnetAddress(): Boolean? = runCatching {
        NetworkInterface.getNetworkInterfaces()?.asSequence().orEmpty()
            .filter { it.isUp }
            .flatMap { it.inetAddresses.asSequence() }
            .any { (it is Inet4Address || it is Inet6Address) && isTailnetCandidate(it.hostAddress.orEmpty()) }
    }.getOrNull()
}
