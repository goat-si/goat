package si.goat.mobile.features.remotebrowser

import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

data class RemoteBrowserControlTarget(
    val threadId: String,
    val surface: RemoteBrowserSurface,
)

sealed interface RemoteBrowserReleaseOutcome {
    data object Succeeded : RemoteBrowserReleaseOutcome
    data object Superseded : RemoteBrowserReleaseOutcome
    data object SessionClosed : RemoteBrowserReleaseOutcome
    data class FailedRetrying(val error: Throwable) : RemoteBrowserReleaseOutcome
}

sealed interface RemoteBrowserReconcileOutcome {
    data object Ok : RemoteBrowserReconcileOutcome
    data class Failed(val error: Throwable) : RemoteBrowserReconcileOutcome
}

/**
 * Process-wide per-(thread, surface) FIFO control queue and lifecycle-independent release
 * reconciler (RN liveViewControlQueue.ts:51-56,158-290).
 *
 * - Serializes takes and releases on the same (threadId, surface) across ViewModels.
 * - Tracks monotonic per-tab ownership tokens so a dead VM's delayed retry never releases
 *   a lease claimed by a newer holder.
 * - Retries failed releases with capped backoff (250ms..5000ms) until confirmed, superseded,
 *   or the session closes.
 */
class RemoteBrowserControlQueue {
    private class UnresolvedRelease(
        val tabId: String?,
        val token: Long,
        val client: RemoteBrowserClient,
        val isDisconnected: () -> Boolean,
        val onSettled: MutableList<() -> Unit> = mutableListOf(),
    )

    private class TargetSlot {
        val mutex = Mutex()
        val activeTokens = mutableMapOf<String, Long>()
        val unresolved = mutableMapOf<String, UnresolvedRelease>()
        var retryJob: Job? = null
        var retryAttempt: Int = 0
    }

    private val lock = Any()
    private val nextToken = AtomicLong(0L)
    private val slots = mutableMapOf<RemoteBrowserControlTarget, TargetSlot>()

    private fun slotFor(target: RemoteBrowserControlTarget): TargetSlot = synchronized(lock) {
        slots.getOrPut(target) { TargetSlot() }
    }

    fun allocateToken(): Long = nextToken.incrementAndGet()

    fun claimOwnership(target: RemoteBrowserControlTarget, tabId: String?): Long {
        val token = nextToken.incrementAndGet()
        val settled = mutableListOf<() -> Unit>()
        synchronized(lock) {
            val slot = slots.getOrPut(target) { TargetSlot() }
            val tabKey = tabId.orEmpty()
            slot.activeTokens[tabKey] = token
            val existing = slot.unresolved[tabKey]
            if (existing != null && existing.token < token) {
                slot.unresolved.remove(tabKey)
                settled.addAll(existing.onSettled)
                if (slot.unresolved.isEmpty()) {
                    slot.retryJob?.cancel()
                    slot.retryJob = null
                    slot.retryAttempt = 0
                }
            }
        }
        settled.forEach { it() }
        return token
    }

    fun isSuperseded(target: RemoteBrowserControlTarget, tabId: String?, token: Long): Boolean = synchronized(lock) {
        val current = slots[target]?.activeTokens?.get(tabId.orEmpty())
        current != null && current > token
    }

    fun hasUnresolved(target: RemoteBrowserControlTarget): Boolean = synchronized(lock) {
        slots[target]?.unresolved?.isNotEmpty() == true
    }

    fun clearUnresolved(target: RemoteBrowserControlTarget, tabId: String?) {
        val settled = mutableListOf<() -> Unit>()
        synchronized(lock) {
            val slot = slots[target] ?: return
            val existing = slot.unresolved.remove(tabId.orEmpty()) ?: return
            settled.addAll(existing.onSettled)
            if (slot.unresolved.isEmpty()) {
                slot.retryJob?.cancel()
                slot.retryJob = null
                slot.retryAttempt = 0
            }
        }
        settled.forEach { it() }
    }

    fun clearAll(target: RemoteBrowserControlTarget) {
        val settled = mutableListOf<() -> Unit>()
        synchronized(lock) {
            val slot = slots[target] ?: return
            slot.unresolved.values.forEach { settled.addAll(it.onSettled) }
            slot.unresolved.clear()
            slot.retryJob?.cancel()
            slot.retryJob = null
            slot.retryAttempt = 0
        }
        settled.forEach { it() }
    }

    fun <T> enqueue(
        target: RemoteBrowserControlTarget,
        scope: CoroutineScope = RemoteBrowserControlQueue.scope,
        block: suspend () -> T,
    ): Deferred<T> {
        val slot = slotFor(target)
        val result = CompletableDeferred<T>()
        scope.launch {
            try {
                val value = slot.mutex.withLock { block() }
                result.complete(value)
            } catch (cancelled: CancellationException) {
                result.cancel(cancelled)
                throw cancelled
            } catch (error: Throwable) {
                result.completeExceptionally(error)
            }
        }
        return result
    }

    fun enqueueRelease(
        target: RemoteBrowserControlTarget,
        tabId: String?,
        token: Long,
        client: RemoteBrowserClient,
        scope: CoroutineScope = RemoteBrowserControlQueue.scope,
        isDisconnected: () -> Boolean = { false },
        onSettled: () -> Unit = {},
    ): Deferred<RemoteBrowserReleaseOutcome> = enqueue(target, scope) {
        releaseInLockedSlot(target, tabId, token, client, scope, isDisconnected, onSettled)
    }

    suspend fun releaseInLockedSlot(
        target: RemoteBrowserControlTarget,
        tabId: String?,
        token: Long,
        client: RemoteBrowserClient,
        scope: CoroutineScope = RemoteBrowserControlQueue.scope,
        isDisconnected: () -> Boolean = { false },
        onSettled: () -> Unit = {},
    ): RemoteBrowserReleaseOutcome {
        if (isSuperseded(target, tabId, token)) {
            onSettled()
            return RemoteBrowserReleaseOutcome.Superseded
        }
        return try {
            client.releaseControl(target.threadId, target.surface, tabId)
            removeUnresolved(target, tabId, token, onSettled)
            RemoteBrowserReleaseOutcome.Succeeded
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            if (isRemoteBrowserSessionClosedError(error) || isDisconnected()) {
                clearAll(target)
                onSettled()
                RemoteBrowserReleaseOutcome.SessionClosed
            } else {
                recordUnresolvedAndSchedule(target, tabId, token, client, scope, isDisconnected, onSettled)
                RemoteBrowserReleaseOutcome.FailedRetrying(error)
            }
        }
    }

    suspend fun reconcileInLockedSlot(
        target: RemoteBrowserControlTarget,
        overrideClient: RemoteBrowserClient?,
    ): RemoteBrowserReconcileOutcome {
        val snapshot = synchronized(lock) {
            slots[target]?.unresolved?.entries?.map { it.key to it.value }.orEmpty()
        }
        if (snapshot.isEmpty()) return RemoteBrowserReconcileOutcome.Ok
        var firstError: Throwable? = null
        for ((tabKey, entry) in snapshot) {
            if (isSuperseded(target, entry.tabId, entry.token)) {
                removeEntry(target, tabKey, entry)
                continue
            }
            if (entry.isDisconnected()) {
                clearAll(target)
                return RemoteBrowserReconcileOutcome.Ok
            }
            val releaseClient = overrideClient ?: entry.client
            try {
                releaseClient.releaseControl(target.threadId, target.surface, entry.tabId)
                removeEntry(target, tabKey, entry)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                if (isRemoteBrowserSessionClosedError(error) || entry.isDisconnected()) {
                    clearAll(target)
                    return RemoteBrowserReconcileOutcome.Ok
                }
                if (firstError == null) firstError = error
            }
        }
        val remaining = synchronized(lock) { slots[target]?.unresolved?.isNotEmpty() == true }
        if (!remaining) {
            clearAll(target)
            return RemoteBrowserReconcileOutcome.Ok
        }
        return RemoteBrowserReconcileOutcome.Failed(firstError ?: IllegalStateException("Could not release control."))
    }

    fun ensureRetryScheduled(
        target: RemoteBrowserControlTarget,
        scope: CoroutineScope = RemoteBrowserControlQueue.scope,
    ) {
        synchronized(lock) {
            val slot = slots[target] ?: return
            if (slot.unresolved.isNotEmpty() && (slot.retryJob == null || slot.retryJob?.isActive != true)) {
                slot.retryAttempt = 0
                scheduleRetryLocked(target, slot, scope)
            }
        }
    }

    private fun removeEntry(target: RemoteBrowserControlTarget, tabKey: String, entry: UnresolvedRelease) {
        val settled = mutableListOf<() -> Unit>()
        synchronized(lock) {
            val slot = slots[target] ?: return
            if (slot.unresolved[tabKey] === entry) {
                slot.unresolved.remove(tabKey)
                settled.addAll(entry.onSettled)
                if (slot.unresolved.isEmpty()) {
                    slot.retryJob?.cancel()
                    slot.retryJob = null
                    slot.retryAttempt = 0
                }
            }
        }
        settled.forEach { it() }
    }

    private fun removeUnresolved(
        target: RemoteBrowserControlTarget,
        tabId: String?,
        token: Long,
        onSettled: () -> Unit,
    ) {
        val settled = mutableListOf<() -> Unit>()
        synchronized(lock) {
            val slot = slots[target]
            if (slot != null) {
                val tabKey = tabId.orEmpty()
                val existing = slot.unresolved[tabKey]
                if (existing != null && existing.token <= token) {
                    slot.unresolved.remove(tabKey)
                    settled.addAll(existing.onSettled)
                    if (slot.unresolved.isEmpty()) {
                        slot.retryJob?.cancel()
                        slot.retryJob = null
                        slot.retryAttempt = 0
                    }
                }
            }
        }
        settled.forEach { it() }
        onSettled()
    }

    private fun recordUnresolvedAndSchedule(
        target: RemoteBrowserControlTarget,
        tabId: String?,
        token: Long,
        client: RemoteBrowserClient,
        scope: CoroutineScope,
        isDisconnected: () -> Boolean,
        onSettled: () -> Unit,
    ) {
        val supersededSettled = mutableListOf<() -> Unit>()
        synchronized(lock) {
            val slot = slots.getOrPut(target) { TargetSlot() }
            val tabKey = tabId.orEmpty()
            val active = slot.activeTokens[tabKey]
            if (active != null && active > token) {
                supersededSettled.add(onSettled)
                return@synchronized
            }
            val existing = slot.unresolved[tabKey]
            val callbacks = mutableListOf<() -> Unit>()
            if (existing != null) {
                if (existing.token < token) {
                    supersededSettled.addAll(existing.onSettled)
                } else if (existing.token == token) {
                    callbacks.addAll(existing.onSettled)
                }
            }
            callbacks.add(onSettled)
            slot.unresolved[tabKey] = UnresolvedRelease(
                tabId = tabId,
                token = token,
                client = client,
                isDisconnected = isDisconnected,
                onSettled = callbacks,
            )
            slot.retryAttempt = 0
            scheduleRetryLocked(target, slot, scope)
        }
        supersededSettled.forEach { it() }
    }

    private fun scheduleRetryLocked(
        target: RemoteBrowserControlTarget,
        slot: TargetSlot,
        scope: CoroutineScope,
    ) {
        if (slot.unresolved.isEmpty()) {
            slot.retryJob?.cancel()
            slot.retryJob = null
            slot.retryAttempt = 0
            return
        }
        slot.retryJob?.cancel()
        val attempt = slot.retryAttempt
        val delayMs = remoteBrowserReleaseRetryDelayMs(attempt)
        var launched: Job? = null
        launched = scope.launch(start = CoroutineStart.LAZY) {
            delay(delayMs)
            if (!isActive) return@launch
            val shouldRun = synchronized(lock) {
                if (slot.retryJob !== launched) {
                    false
                } else {
                    slot.retryJob = null
                    slot.unresolved.isNotEmpty()
                }
            }
            if (!shouldRun) return@launch
            slot.mutex.withLock {
                val outcome = reconcileInLockedSlot(target, overrideClient = null)
                synchronized(lock) {
                    if (slot.unresolved.isEmpty()) {
                        slot.retryAttempt = 0
                    } else if (outcome is RemoteBrowserReconcileOutcome.Failed && slot.retryJob == null) {
                        slot.retryAttempt = attempt + 1
                        scheduleRetryLocked(target, slot, scope)
                    }
                }
            }
        }
        slot.retryJob = launched
        launched.start()
    }

    companion object {
        val scope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val shared: RemoteBrowserControlQueue = RemoteBrowserControlQueue()
    }
}
