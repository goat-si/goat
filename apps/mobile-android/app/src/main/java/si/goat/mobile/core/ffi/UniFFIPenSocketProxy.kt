package si.goat.mobile.core.ffi

import org.json.JSONObject
import java.nio.charset.StandardCharsets
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections

/**
 * Zero-reflection callback dispatcher and per-socket FIFO executor backing compile-time
 * `DirectNativeClientListenersUniFfi` (`expo.modules.goatpenrs.core.PenSocketListener`).
 *
 * CRITICAL ART/JNA THREADING INVARIANT:
 * Every JNA callback (`onOpen`, `onTextFrame`, `onBinaryFrame`, `onClose`) arrives on a Rust
 * Tokio thread attached to ART by JNA's default `CallbackThreadInitializer(detach=true)`.
 * Calling back into Rust (`attachSocket`, `ingestRawFrame`, `sendText`, `onSocketClosed`)
 * synchronously on that thread triggers a nested JNA callback (`NativeClientWakeListener`) whose
 * exit calls `DetachCurrentThread()` while the outer `PenSocketListener` Java frame is still on
 * the stack, aborting ART (`runtime.cc:2584 attempting to detach while still running code`).
 *
 * Therefore every callback copies pure JVM values out of `args` and dispatches all work onto a
 * per-socket ordered JVM [callbackExecutor] (backed by a shared worker pool so machines never
 * head-of-line block each other), returning immediately on the Rust/JNA thread with ZERO
 * synchronous Rust/JNA re-entry while preserving strict FIFO `onOpen -> frame -> onClose` order.
 */
internal object UniFFIPenSocketProxy {

    /**
     * Lock-free dual-lane FIFO serializing executor backed by a shared multi-thread [workerPool].
     * Guarantees strict per-key FIFO ordering within each lane without head-of-line blocking other
     * keys, drains [urgentQueue] (`onOpen`, `onClose`, `rpc_response`, `phone_hello`, `ping`,
     * `memory_status`, active thread deltas) strictly ahead of [bulkQueue] (`card_*`, `bot_*`,
     * `inbox`, `fleet*`, `projects`) so interactive RPC replies never starve behind 20-host
     * `card_changed` bursts, and yields its worker back to the pool every [maxTasksPerQuantum]
     * tasks so a chatty socket cannot starve other machines.
     */
    internal class PerKeySerializingExecutor(
        private val workerPool: Executor,
        private val maxTasksPerQuantum: Int = 16,
    ) : Executor {
        private val urgentQueue = ConcurrentLinkedQueue<Runnable>()
        private val bulkQueue = ConcurrentLinkedQueue<Runnable>()
        private val scheduled = AtomicBoolean(false)

        override fun execute(command: Runnable) = executeUrgent(command)

        fun executeUrgent(command: Runnable) {
            urgentQueue.add(command)
            scheduleDrain()
        }

        fun executeBulk(command: Runnable) {
            bulkQueue.add(command)
            scheduleDrain()
        }

        private fun scheduleDrain() {
            if (!scheduled.compareAndSet(false, true)) return
            try {
                workerPool.execute {
                    try {
                        var processed = 0
                        while (processed < maxTasksPerQuantum) {
                            val next = urgentQueue.poll() ?: bulkQueue.poll() ?: break
                            next.run()
                            processed += 1
                        }
                    } finally {
                        scheduled.set(false)
                        if (!urgentQueue.isEmpty() || !bulkQueue.isEmpty()) {
                            try {
                                scheduleDrain()
                            } catch (_: RejectedExecutionException) {
                                // Pool shutting down; drop remaining trailing callbacks cleanly.
                            }
                        }
                    }
                }
            } catch (rejected: RejectedExecutionException) {
                scheduled.set(false)
                throw rejected
            }
        }
    }

    internal val pingJsonParseCount = AtomicLong(0L)

    internal const val MAX_CARD_COALESCE_BATCH: Int = 256

    private val CARD_BARRIER_BULK_TYPES: Set<String> = setOf(
        "cards_changed",
        "card_removed",
        "cards_caught_up",
        "card_page",
        // The counts of a machine that starts over come after its cards_reset, which clears them.
        "group_rollups",
    )

    private val BOT_PRIORITY_FRAME_TYPES: Set<String> = setOf(
        "bot_changed",
        "bots_changed",
        "bot_removed",
        "bots_reset",
        "bot_profiles",
    )

    /**
     * Classifies high-volume workspace broadcast frames that can be deprioritized behind urgent
     * RPC replies, `phone_hello`, `memory_status`, local `cards_reset`, `bot_*` roster frames,
     * and live thread streaming deltas on a single socket without violating FIFO ordering among
     * bulk workspace updates (Build 7 P0 + Beta .12 burst guard).
     */
    internal fun isBulkInboundFrameType(topType: String?): Boolean = when (topType) {
        "card_changed",
        "cards_changed",
        "card_removed",
        "cards_caught_up",
        "card_page",
        "group_rollups",
        "inbox",
        "fleet",
        "fleet_summary",
        "fleet_delta",
        "projects",
        "host_status",
        "settings",
        -> true
        else -> false
    }

    private data class PendingCardFrame(
        val seq: Long,
        val resetEpoch: Long,
        val socketId: String,
        val rawJson: String,
    )

    internal data class CardChangedParts(
        val subId: String?,
        val rawCardObject: String,
    )

    /**
     * Zero-reflection callback dispatcher used by compile-time `DirectNativeClientListenersUniFfi`
     * (`uniffiDirect`). Copies pure JVM values and dispatches strictly off the JNA/Tokio thread in
     * FIFO order, coalescing consecutive `card_changed` frames into batched `cards_changed`
     * payloads (up to [MAX_CARD_COALESCE_BATCH] cards) while unblocking `bot_*` frames ahead of
     * large card bursts and preserving `cards_reset` / `card_removed` / `cards_caught_up` ordering.
     */
    internal class Dispatcher(
        private val environmentId: String,
        private val callbackExecutor: Executor,
        private val onAttach: (socketId: String, nowMs: Long) -> Long,
        private val onIngest: (socketId: String, epoch: Long, text: String, nowMs: Long) -> Unit,
        private val onSendRaw: (socketId: String, payloadJson: String) -> Unit,
        private val onClosed: (socketId: String, epoch: Long, code: Int, reason: String, refusalReason: String?, nowMs: Long) -> Unit,
        private val onInboundFrame: (socketId: String, text: String) -> Unit,
        private val onInboundBinaryFrame: ((socketId: String, data: ByteArray) -> Boolean)? = null,
        private val onOpenPath: (socketId: String, path: String) -> Unit = { _, _ -> },
        private val onOfferZstd: ((socketId: String) -> Unit)? = null,
    ) {
        private val attachmentEpoch = AtomicLong(0L)
        private val closedSockets = ConcurrentHashMap.newKeySet<String>()
        private val pendingCards = ConcurrentLinkedQueue<PendingCardFrame>()
        private val cardSeq = AtomicLong(0L)
        private val localResetEpoch = AtomicLong(0L)
        private val appliedResetEpoch = AtomicLong(0L)
        private val cardDrainScheduled = AtomicBoolean(false)

        fun onOpen(socketId: String, path: String) {
            val nowMs = System.currentTimeMillis()
            if (socketId.isNotBlank()) closedSockets.remove(socketId)
            dispatchOffJnaThread(callbackExecutor, bulk = false) {
                runCatching {
                    val epoch = onAttach(socketId, nowMs)
                    attachmentEpoch.set(epoch)
                    onOfferZstd?.let { offer ->
                        runCatching { offer(socketId) }
                            .onFailure { err ->
                                GoatCoreLog.w("client_ws.zstd/1 offer skipped env=$environmentId socketId=$socketId: ${err.message}")
                            }
                    }
                    onOpenPath(socketId, path)
                    GoatCoreLog.i("Pen socket opened env=$environmentId socketId=$socketId epoch=$epoch path=$path")
                }.onFailure { err ->
                    GoatCoreLog.e("Pen socket onOpen attach failed env=$environmentId socketId=$socketId", err)
                }
            }
        }

        fun onTextFrame(socketId: String, text: String) {
            if (text.isBlank() || (socketId.isNotBlank() && closedSockets.contains(socketId))) return
            enqueueDecodedFrame(socketId, text)
        }

        fun onBinaryFrame(socketId: String, data: ByteArray?) {
            if (data == null || data.isEmpty() || (socketId.isNotBlank() && closedSockets.contains(socketId))) return
            val binaryHandler = onInboundBinaryFrame
            if (binaryHandler != null) {
                dispatchOffJnaThread(callbackExecutor, bulk = false) {
                    if (socketId.isNotBlank() && closedSockets.contains(socketId)) return@dispatchOffJnaThread
                    val consumed = runCatching { binaryHandler(socketId, data) }.getOrDefault(false)
                    if (!consumed) {
                        val text = String(data, StandardCharsets.UTF_8)
                        if (text.isNotBlank()) enqueueDecodedFrame(socketId, text)
                    }
                }
                return
            }
            val text = String(data, StandardCharsets.UTF_8)
            if (text.isBlank()) return
            enqueueDecodedFrame(socketId, text)
        }

        private fun enqueueDecodedFrame(socketId: String, text: String) {
            val topType = extractTopLevelFrameType(text)
            if (topType == "card_changed") {
                val seq = cardSeq.incrementAndGet()
                val resetEpoch = localResetEpoch.get()
                pendingCards.add(PendingCardFrame(seq, resetEpoch, socketId, text))
                scheduleCardBatchDrain()
                return
            }
            if (topType == "cards_reset") {
                val isLocalReset = !hasTopLevelMachineKey(text)
                if (isLocalReset) {
                    val resetEpoch = localResetEpoch.incrementAndGet()
                    dispatchOffJnaThread(callbackExecutor, bulk = false) {
                        if (socketId.isNotBlank() && closedSockets.contains(socketId)) return@dispatchOffJnaThread
                        handleFrame(
                            environmentId = environmentId,
                            socketId = socketId,
                            epoch = attachmentEpoch.get(),
                            text = text,
                            preScannedTopType = topType,
                            onIngest = onIngest,
                            onSendRaw = onSendRaw,
                            onInboundFrame = onInboundFrame,
                        )
                        appliedResetEpoch.updateAndGet { current -> maxOf(current, resetEpoch) }
                        if (!pendingCards.isEmpty()) {
                            scheduleCardBatchDrain()
                        }
                    }
                } else {
                    val barrierSeq = cardSeq.get()
                    val enqueuedResetEpoch = localResetEpoch.get()
                    dispatchOffJnaThread(callbackExecutor, bulk = true) {
                        if (socketId.isNotBlank() && closedSockets.contains(socketId)) return@dispatchOffJnaThread
                        if (enqueuedResetEpoch < localResetEpoch.get()) return@dispatchOffJnaThread
                        drainPendingCards(
                            upToSeq = barrierSeq,
                            flushAll = true,
                            targetResetEpoch = enqueuedResetEpoch,
                        )
                        if (enqueuedResetEpoch < localResetEpoch.get()) return@dispatchOffJnaThread
                        handleFrame(
                            environmentId = environmentId,
                            socketId = socketId,
                            epoch = attachmentEpoch.get(),
                            text = text,
                            preScannedTopType = topType,
                            onIngest = onIngest,
                            onSendRaw = onSendRaw,
                            onInboundFrame = onInboundFrame,
                        )
                    }
                }
                return
            }
            if (topType in BOT_PRIORITY_FRAME_TYPES) {
                dispatchOffJnaThread(callbackExecutor, bulk = false) {
                    if (socketId.isNotBlank() && closedSockets.contains(socketId)) return@dispatchOffJnaThread
                    handleFrame(
                        environmentId = environmentId,
                        socketId = socketId,
                        epoch = attachmentEpoch.get(),
                        text = text,
                        preScannedTopType = topType,
                        onIngest = onIngest,
                        onSendRaw = onSendRaw,
                        onInboundFrame = onInboundFrame,
                    )
                }
                return
            }
            if (topType in CARD_BARRIER_BULK_TYPES) {
                val barrierSeq = cardSeq.get()
                val enqueuedResetEpoch = localResetEpoch.get()
                dispatchOffJnaThread(callbackExecutor, bulk = true) {
                    if (socketId.isNotBlank() && closedSockets.contains(socketId)) return@dispatchOffJnaThread
                    if (enqueuedResetEpoch < localResetEpoch.get()) return@dispatchOffJnaThread
                    drainPendingCards(
                        upToSeq = barrierSeq,
                        flushAll = true,
                        targetResetEpoch = enqueuedResetEpoch,
                    )
                    if (enqueuedResetEpoch < localResetEpoch.get()) return@dispatchOffJnaThread
                    handleFrame(
                        environmentId = environmentId,
                        socketId = socketId,
                        epoch = attachmentEpoch.get(),
                        text = text,
                        preScannedTopType = topType,
                        onIngest = onIngest,
                        onSendRaw = onSendRaw,
                        onInboundFrame = onInboundFrame,
                    )
                }
                return
            }
            val bulk = isBulkInboundFrameType(topType)
            dispatchOffJnaThread(callbackExecutor, bulk = bulk) {
                if (socketId.isNotBlank() && closedSockets.contains(socketId)) return@dispatchOffJnaThread
                handleFrame(
                    environmentId = environmentId,
                    socketId = socketId,
                    epoch = attachmentEpoch.get(),
                    text = text,
                    preScannedTopType = topType,
                    onIngest = onIngest,
                    onSendRaw = onSendRaw,
                    onInboundFrame = onInboundFrame,
                )
            }
        }

        private fun scheduleCardBatchDrain() {
            if (!cardDrainScheduled.compareAndSet(false, true)) return
            dispatchOffJnaThread(callbackExecutor, bulk = true) {
                try {
                    drainPendingCards(upToSeq = Long.MAX_VALUE, flushAll = false)
                } finally {
                    cardDrainScheduled.set(false)
                    val nextHead = pendingCards.peek()
                    if (nextHead != null && nextHead.resetEpoch <= appliedResetEpoch.get()) {
                        scheduleCardBatchDrain()
                    }
                }
            }
        }

        private fun drainPendingCards(
            upToSeq: Long,
            flushAll: Boolean,
            targetResetEpoch: Long? = null,
        ) {
            var remainingBudget = if (flushAll) Int.MAX_VALUE else MAX_CARD_COALESCE_BATCH
            val batchCards = ArrayList<String>(64)
            var batchSocketId: String? = null
            var batchSubId: String? = null
            var batchResetEpoch = -1L
            var singleRawFallback: String? = null

            fun flushBatch() {
                val sid = batchSocketId ?: return
                if (batchCards.isEmpty()) {
                    batchSocketId = null
                    batchSubId = null
                    batchResetEpoch = -1L
                    singleRawFallback = null
                    return
                }
                val stillCurrentEpoch = batchResetEpoch >= localResetEpoch.get()
                if (stillCurrentEpoch && (sid.isBlank() || !closedSockets.contains(sid))) {
                    val (payload, typeTag) = if (batchCards.size == 1 && singleRawFallback != null) {
                        singleRawFallback!! to "card_changed"
                    } else {
                        buildCardsChangedBatchJson(batchSubId, batchCards) to "cards_changed"
                    }
                    handleFrame(
                        environmentId = environmentId,
                        socketId = sid,
                        epoch = attachmentEpoch.get(),
                        text = payload,
                        preScannedTopType = typeTag,
                        onIngest = onIngest,
                        onSendRaw = onSendRaw,
                        onInboundFrame = onInboundFrame,
                    )
                }
                batchCards.clear()
                batchSocketId = null
                batchSubId = null
                batchResetEpoch = -1L
                singleRawFallback = null
            }

            while (remainingBudget > 0) {
                val head = pendingCards.peek() ?: break
                if (head.seq > upToSeq) break
                val currentAppliedReset = appliedResetEpoch.get()
                if (head.resetEpoch > currentAppliedReset) break
                if (targetResetEpoch != null && head.resetEpoch > targetResetEpoch) break
                val item = pendingCards.poll() ?: break
                if (item.resetEpoch < localResetEpoch.get()) continue
                if (item.socketId.isNotBlank() && closedSockets.contains(item.socketId)) continue
                remainingBudget -= 1
                val parts = extractCardChangedParts(item.rawJson)
                if (parts == null) {
                    flushBatch()
                    if (item.resetEpoch >= localResetEpoch.get()) {
                        handleFrame(
                            environmentId = environmentId,
                            socketId = item.socketId,
                            epoch = attachmentEpoch.get(),
                            text = item.rawJson,
                            preScannedTopType = "card_changed",
                            onIngest = onIngest,
                            onSendRaw = onSendRaw,
                            onInboundFrame = onInboundFrame,
                        )
                    }
                    continue
                }
                val sameGroup = batchSocketId == item.socketId &&
                    batchSubId == parts.subId &&
                    batchResetEpoch == item.resetEpoch
                if (!sameGroup || batchCards.size >= MAX_CARD_COALESCE_BATCH) {
                    flushBatch()
                    batchSocketId = item.socketId
                    batchSubId = parts.subId
                    batchResetEpoch = item.resetEpoch
                    singleRawFallback = item.rawJson
                } else {
                    singleRawFallback = null
                }
                batchCards.add(parts.rawCardObject)
            }
            flushBatch()
        }

        fun onClose(
            socketId: String,
            code: Int,
            reason: String,
            clean: Boolean,
            refusalReason: String?,
            error: String?,
        ) {
            val nowMs = System.currentTimeMillis()
            if (socketId.isNotBlank()) closedSockets.add(socketId)
            dispatchOffJnaThread(callbackExecutor, bulk = false) {
                if (socketId.isNotBlank()) {
                    pendingCards.removeIf { it.socketId == socketId }
                }
                GoatCoreLog.w(
                    "Pen socket closed env=$environmentId socketId=$socketId code=$code " +
                        "clean=$clean refusalReason=$refusalReason reason=$reason error=$error",
                )
                runCatching {
                    onClosed(socketId, attachmentEpoch.get(), code, reason, refusalReason, nowMs)
                }.onFailure { err ->
                    GoatCoreLog.e("Pen socket onClose dispatch failed env=$environmentId socketId=$socketId", err)
                }
            }
        }
    }

    private fun dispatchOffJnaThread(executor: Executor, bulk: Boolean = false, task: () -> Unit) {
        try {
            if (bulk && executor is PerKeySerializingExecutor) {
                executor.executeBulk(task)
            } else if (executor is PerKeySerializingExecutor) {
                executor.executeUrgent(task)
            } else {
                executor.execute(task)
            }
        } catch (_: RejectedExecutionException) {
            // Bridge is shutting down; drop trailing native callback cleanly.
        }
    }

    /**
     * Allocation-free depth-1 JSON scanner that extracts the string value of the top-level `"type"`
     * property without building a [JSONObject] tree. Returns `null` if the input is not a JSON
     * object or if `"type"` has escapes/non-string value so callers can fall back to [JSONObject].
     */
    internal fun extractTopLevelFrameType(rawJson: String): String? {
        val len = rawJson.length
        var i = 0
        while (i < len && rawJson[i] <= ' ') i++
        if (i >= len || rawJson[i] != '{') return null
        i++
        while (i < len) {
            while (i < len && (rawJson[i] <= ' ' || rawJson[i] == ',')) i++
            if (i >= len || rawJson[i] == '}') return null
            if (rawJson[i] != '"') return null
            val keyStart = i + 1
            val keyEnd = scanJsonStringEnd(rawJson, keyStart)
            if (keyEnd < 0) return null
            val isTypeKey = (keyEnd - keyStart == 4) && rawJson.regionMatches(keyStart, "type", 0, 4)
            i = keyEnd + 1
            while (i < len && rawJson[i] <= ' ') i++
            if (i >= len || rawJson[i] != ':') return null
            i++
            while (i < len && rawJson[i] <= ' ') i++
            if (i >= len) return null
            if (isTypeKey) {
                if (rawJson[i] != '"') return null
                val valStart = i + 1
                var j = valStart
                while (j < len) {
                    val ch = rawJson[j]
                    if (ch == '\\') return null // fall back to JSONObject for escaped strings
                    if (ch == '"') return rawJson.substring(valStart, j)
                    j++
                }
                return null
            }
            i = skipJsonValue(rawJson, i)
            if (i < 0) return null
        }
        return null
    }

    private fun scanJsonStringEnd(s: String, startAfterQuote: Int): Int {
        val len = s.length
        var i = startAfterQuote
        while (i < len) {
            val ch = s[i]
            if (ch == '\\') {
                i += 2
                continue
            }
            if (ch == '"') return i
            i++
        }
        return -1
    }

    private fun skipJsonValue(s: String, start: Int): Int {
        val len = s.length
        if (start >= len) return -1
        return when (s[start]) {
            '"' -> {
                val end = scanJsonStringEnd(s, start + 1)
                if (end < 0) -1 else end + 1
            }
            '{', '[' -> {
                var depth = 1
                var i = start + 1
                while (i < len && depth > 0) {
                    when (s[i]) {
                        '"' -> {
                            val end = scanJsonStringEnd(s, i + 1)
                            if (end < 0) return -1
                            i = end + 1
                        }
                        '{', '[' -> {
                            depth++
                            i++
                        }
                        '}', ']' -> {
                            depth--
                            i++
                        }
                        else -> i++
                    }
                }
                if (depth == 0) i else -1
            }
            else -> {
                var i = start
                while (i < len && s[i] != ',' && s[i] != '}' && s[i] != ']' && s[i] > ' ') i++
                if (i == start) -1 else i
            }
        }
    }

    /**
     * Allocation-free depth-1 scan returning true when a top-level `"machine"` property has a
     * non-null value (distinguishes remote-peer `cards_reset` from a full local `cards_reset`).
     */
    internal fun hasTopLevelMachineKey(rawJson: String): Boolean {
        val len = rawJson.length
        var i = 0
        while (i < len && rawJson[i] <= ' ') i++
        if (i >= len || rawJson[i] != '{') return false
        i++
        while (i < len) {
            while (i < len && (rawJson[i] <= ' ' || rawJson[i] == ',')) i++
            if (i >= len || rawJson[i] == '}') return false
            if (rawJson[i] != '"') return false
            val keyStart = i + 1
            val keyEnd = scanJsonStringEnd(rawJson, keyStart)
            if (keyEnd < 0) return false
            val isMachineKey = (keyEnd - keyStart == 7) && rawJson.regionMatches(keyStart, "machine", 0, 7)
            i = keyEnd + 1
            while (i < len && rawJson[i] <= ' ') i++
            if (i >= len || rawJson[i] != ':') return false
            i++
            while (i < len && rawJson[i] <= ' ') i++
            if (i >= len) return false
            if (isMachineKey) {
                return !(rawJson.regionMatches(i, "null", 0, 4) &&
                    (i + 4 >= len || rawJson[i + 4] == ',' || rawJson[i + 4] == '}' || rawJson[i + 4] <= ' '))
            }
            i = skipJsonValue(rawJson, i)
            if (i < 0) return false
        }
        return false
    }

    /**
     * Allocation-free depth-1 extractor for `{"type":"card_changed","subId":...,"card":{...}}`
     * so consecutive `card_changed` frames coalesce into `cards_changed` without parsing JSON.
     * Returns `null` if unexpected top-level properties (such as `"machine"`) or malformed JSON
     * are present so callers safely fall back to forwarding the raw frame untouched.
     */
    internal fun extractCardChangedParts(rawJson: String): CardChangedParts? {
        val len = rawJson.length
        var i = 0
        while (i < len && rawJson[i] <= ' ') i++
        if (i >= len || rawJson[i] != '{') return null
        i++
        var subId: String? = null
        var rawCard: String? = null
        while (i < len) {
            while (i < len && (rawJson[i] <= ' ' || rawJson[i] == ',')) i++
            if (i >= len) return null
            if (rawJson[i] == '}') {
                return rawCard?.let { CardChangedParts(subId, it) }
            }
            if (rawJson[i] != '"') return null
            val keyStart = i + 1
            val keyEnd = scanJsonStringEnd(rawJson, keyStart)
            if (keyEnd < 0) return null
            val keyLen = keyEnd - keyStart
            i = keyEnd + 1
            while (i < len && rawJson[i] <= ' ') i++
            if (i >= len || rawJson[i] != ':') return null
            i++
            while (i < len && rawJson[i] <= ' ') i++
            if (i >= len) return null
            when {
                keyLen == 4 && rawJson.regionMatches(keyStart, "type", 0, 4) -> {
                    i = skipJsonValue(rawJson, i)
                    if (i < 0) return null
                }
                keyLen == 5 && rawJson.regionMatches(keyStart, "subId", 0, 5) -> {
                    if (rawJson[i] == '"') {
                        val valStart = i + 1
                        val valEnd = scanJsonStringEnd(rawJson, valStart)
                        if (valEnd < 0) return null
                        val rawSub = rawJson.substring(valStart, valEnd)
                        if (rawSub.indexOf('\\') >= 0) return null
                        subId = rawSub
                        i = valEnd + 1
                    } else if (rawJson.regionMatches(i, "null", 0, 4)) {
                        subId = null
                        i += 4
                    } else {
                        return null
                    }
                }
                keyLen == 4 && rawJson.regionMatches(keyStart, "card", 0, 4) -> {
                    if (rawJson[i] != '{') return null
                    val valEnd = skipJsonValue(rawJson, i)
                    if (valEnd < 0) return null
                    rawCard = rawJson.substring(i, valEnd)
                    i = valEnd
                }
                else -> return null
            }
        }
        return null
    }

    internal fun buildCardsChangedBatchJson(subId: String?, rawCardObjects: List<String>): String {
        var capacity = 48 + (subId?.length ?: 0)
        for (card in rawCardObjects) capacity += card.length + 1
        val sb = StringBuilder(capacity)
        sb.append("{\"type\":\"cards_changed\"")
        if (subId != null) {
            sb.append(",\"subId\":\"")
            sb.append(subId)
            sb.append('"')
        }
        sb.append(",\"cards\":[")
        for (idx in rawCardObjects.indices) {
            if (idx > 0) sb.append(',')
            sb.append(rawCardObjects[idx])
        }
        sb.append("]}")
        return sb.toString()
    }

    internal fun buildPongReplyIfPing(rawJson: String): String? {
        val topType = extractTopLevelFrameType(rawJson)
        if (topType != null && topType != "ping") return null
        if (topType == null && !rawJson.contains("\"ping\"")) return null
        pingJsonParseCount.incrementAndGet()
        val obj = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
        if (obj.optString("type", "") != "ping") return null
        val at = obj.optString("at", "").ifBlank {
            LiveGoatCoreClientProjections.formatRfc3339Utc(System.currentTimeMillis())
        }
        return JSONObject().apply {
            put("type", "pong")
            put("at", at)
        }.toString()
    }

    private fun handleFrame(
        environmentId: String,
        socketId: String,
        epoch: Long,
        text: String,
        preScannedTopType: String? = null,
        onIngest: (socketId: String, epoch: Long, text: String, nowMs: Long) -> Unit,
        onSendRaw: (socketId: String, payloadJson: String) -> Unit,
        onInboundFrame: (socketId: String, text: String) -> Unit,
    ) {
        if (text.isBlank()) return
        val topType = preScannedTopType ?: extractTopLevelFrameType(text)
        val pong = if (topType == "ping" || topType == null) buildPongReplyIfPing(text) else null
        if (pong != null) {
            runCatching { onSendRaw(socketId, pong) }
                .onFailure { err -> GoatCoreLog.w("Failed sending pong env=$environmentId socketId=$socketId", err) }
        }
        runCatching { onIngest(socketId, epoch, text, System.currentTimeMillis()) }
            .onFailure { err -> GoatCoreLog.w("Rust ingestRawFrame failed env=$environmentId", err) }
        // Ping frames carry no UI projection state; avoid redundant downstream dispatch/JSON parse.
        if (pong != null) return
        runCatching { onInboundFrame(socketId, text) }
            .onFailure { err -> GoatCoreLog.w("Inbound HostFrame projection failed env=$environmentId", err) }
    }
}
