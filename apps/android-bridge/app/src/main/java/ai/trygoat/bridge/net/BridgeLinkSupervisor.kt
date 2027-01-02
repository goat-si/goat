package ai.trygoat.bridge.net

import ai.trygoat.bridge.pairing.PairingLink
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

enum class LinkState { OFF, OFFLINE, CONNECTING, CONNECTED, WAITING, NOT_VERIFIED, NEEDS_PAIRING }

/** Keeps one link to the paired computer. It never dials while the phone is offline and never dials twice within a second. */
class BridgeLinkSupervisor(
    private val scope: CoroutineScope,
    private val transport: BridgeTransport,
    private val network: StateFlow<NetworkState>,
    private val policy: ReconnectPolicy,
    private val deviceId: () -> String,
    private val pairing: () -> PairingLink?,
    private val openSession: (BridgeTransport.Link) -> Session,
    private val onRefused: () -> Unit,
    private val onStopped: () -> Unit,
) {
    interface Session {
        fun onText(text: String)
        fun close()
    }

    private val mutable = MutableStateFlow(LinkState.OFF)
    val state: StateFlow<LinkState> = mutable
    private var job: Job? = null

    @Synchronized
    fun start() {
        if (job?.isActive == true) return
        job = scope.launch { run() }
    }

    @Synchronized
    fun stop() {
        job?.cancel()
        job = null
        if (mutable.value != LinkState.NEEDS_PAIRING) mutable.value = LinkState.OFF
    }

    private suspend fun run() {
        while (true) {
            val target = pairing()
            if (target == null) {
                mutable.value = LinkState.OFF
                onStopped()
                return
            }
            // A port forward over USB works without any network.
            if (!target.isLoopback && !network.value.isOnline) {
                mutable.value = LinkState.OFFLINE
                network.first { it.isOnline }
                policy.onNetworkChanged()
            }
            mutable.value = LinkState.CONNECTING
            val dialed = network.value.current
            val end = connect(target, dialed)
            if (end == LinkEnd.REFUSED) {
                onRefused()
                mutable.value = LinkState.NEEDS_PAIRING
                onStopped()
                return
            }
            val wait = policy.onEnded()
            mutable.value = if (end == LinkEnd.NOT_VERIFIED) LinkState.NOT_VERIFIED else LinkState.WAITING
            delay(ReconnectPolicy.MIN_MS)
            val remainingMs = (wait - ReconnectPolicy.MIN_MS).coerceAtLeast(1)
            val changed = if (target.isLoopback) {
                // Loopback port forwarding is ungated by Android network state.
                delay(remainingMs)
                null
            } else {
                var lastSeen = dialed
                withTimeoutOrNull(remainingMs) {
                    network.first { state ->
                        val promotedToValidated = lastSeen?.handle == state.defaultHandle &&
                            lastSeen?.isValidated == false &&
                            state.current?.isValidated == true
                        val trigger = state.isOnline && (shouldRebind(dialed, state) || promotedToValidated)
                        lastSeen = state.current
                        trigger
                    }
                }
            }
            if (changed != null) policy.onNetworkChanged()
        }
    }

    private suspend fun connect(target: PairingLink, dialed: NetworkSnapshot?): LinkEnd {
        val end = CompletableDeferred<LinkEnd>()
        val lock = Any()
        val dial = currentCoroutineContext().job
        var session: Session? = null
        val listener = object : BridgeTransport.Listener {
            override fun onOpen(link: BridgeTransport.Link) = synchronized(this@BridgeLinkSupervisor) {
                synchronized(lock) {
                    // A stop that came in while the dial was under way wins.
                    if (end.isCompleted || !dial.isActive) return
                    policy.onConnected()
                    session = openSession(link)
                    mutable.value = LinkState.CONNECTED
                }
            }

            override fun onText(text: String) {
                synchronized(lock) { session }?.onText(text)
            }

            @Suppress("PARAMETER_NAME_CHANGED_ON_OVERRIDE") // "end" is the deferred of this dial here.
            override fun onEnd(reason: LinkEnd) {
                end.complete(reason)
            }
        }
        // A dial that cannot even start is a failed dial. It must not end the app.
        val link = runCatching { transport.open(target, deviceId(), listener) }.getOrNull() ?: return LinkEnd.LOST
        try {
            return coroutineScope {
                val watcher = launch {
                    if (target.isLoopback) return@launch
                    // The socket stays on the old network/IP/DNS and would only fail after a ping timeout.
                    network.first {
                        shouldRebind(
                            dialed,
                            it,
                            allowValidationPromotion = synchronized(lock) { session == null },
                        )
                    }
                    end.complete(LinkEnd.LOST)
                }
                end.await().also { watcher.cancel() }
            }
        } finally {
            // The old socket can take a while to close. Its session must not run operations next to the new one.
            synchronized(lock) {
                end.complete(LinkEnd.LOST)
                session?.close()
                session = null
            }
            link.close()
        }
    }

    private fun shouldRebind(
        from: NetworkSnapshot?,
        to: NetworkState,
        allowValidationPromotion: Boolean = true,
    ): Boolean {
        if (from?.handle != to.defaultHandle) return true
        val next = to.current ?: return false
        if (from.routeKey == next.routeKey) return false
        if (allowValidationPromotion && !from.isValidated && next.isValidated) return true
        return from.interfaceName != next.interfaceName ||
            from.addresses.sorted() != next.addresses.sorted() ||
            from.dnsServers.sorted() != next.dnsServers.sorted()
    }
}

