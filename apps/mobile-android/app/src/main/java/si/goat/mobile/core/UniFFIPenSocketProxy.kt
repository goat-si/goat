package si.goat.mobile.core

import org.json.JSONObject
import si.goat.mobile.core.UniFFIReflectionSupport.readBoolean
import si.goat.mobile.core.UniFFIReflectionSupport.readInt
import si.goat.mobile.core.UniFFIReflectionSupport.readNullableString
import si.goat.mobile.core.UniFFIReflectionSupport.readString
import java.lang.reflect.Proxy
import java.nio.charset.StandardCharsets
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

/**
 * Reflection proxy implementing UniFFI-generated `expo.modules.goatpenrs.core.PenSocketListener`.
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
     * Lock-free FIFO serializing executor backed by a shared multi-thread [workerPool].
     * Guarantees strict per-key FIFO ordering without head-of-line blocking other keys, and yields
     * its worker back to the pool every [maxTasksPerQuantum] tasks so a chatty socket cannot starve
     * other machines when active machines exceed pool size.
     */
    internal class PerKeySerializingExecutor(
        private val workerPool: Executor,
        private val maxTasksPerQuantum: Int = 16,
    ) : Executor {
        private val queue = ConcurrentLinkedQueue<Runnable>()
        private val scheduled = AtomicBoolean(false)

        override fun execute(command: Runnable) {
            queue.add(command)
            scheduleDrain()
        }

        private fun scheduleDrain() {
            if (!scheduled.compareAndSet(false, true)) return
            try {
                workerPool.execute {
                    try {
                        var processed = 0
                        while (processed < maxTasksPerQuantum) {
                            val next = queue.poll() ?: break
                            next.run()
                            processed += 1
                        }
                    } finally {
                        scheduled.set(false)
                        if (!queue.isEmpty()) {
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

    fun build(
        listenerInterface: Class<*>,
        environmentId: String,
        callbackExecutor: Executor,
        onAttach: (socketId: String, nowMs: Long) -> Long,
        onIngest: (socketId: String, epoch: Long, text: String, nowMs: Long) -> Unit,
        onSendRaw: (socketId: String, payloadJson: String) -> Unit,
        onClosed: (socketId: String, epoch: Long, code: Int, reason: String, refusalReason: String?, nowMs: Long) -> Unit,
        onInboundFrame: (socketId: String, text: String) -> Unit,
    ): Any {
        val attachmentEpoch = AtomicLong(0L)
        return Proxy.newProxyInstance(
            listenerInterface.classLoader,
            arrayOf(listenerInterface),
        ) { proxyInstance, method, args ->
            val name = method.name
            when {
                name == "equals" -> proxyInstance === args?.firstOrNull()
                name == "hashCode" -> System.identityHashCode(proxyInstance)
                name == "toString" -> "UniFFIPenSocketProxy($environmentId)@${System.identityHashCode(proxyInstance)}"
                name == "onOpen" || name.startsWith("onOpen-") -> {
                    val socketId = args?.getOrNull(0)?.toString().orEmpty()
                    val path = args?.getOrNull(2)?.toString().orEmpty()
                    val nowMs = System.currentTimeMillis()
                    dispatchOffJnaThread(callbackExecutor) {
                        runCatching {
                            val epoch = onAttach(socketId, nowMs)
                            attachmentEpoch.set(epoch)
                            GoatCoreLog.i("Pen socket opened env=$environmentId socketId=$socketId epoch=$epoch path=$path")
                        }.onFailure { err ->
                            GoatCoreLog.e("Pen socket onOpen attach failed env=$environmentId socketId=$socketId", err)
                        }
                    }
                    Unit
                }
                name == "onTextFrame" || name.startsWith("onTextFrame-") -> {
                    val socketId = args?.getOrNull(0)?.toString().orEmpty()
                    val text = args?.getOrNull(2)?.toString().orEmpty()
                    if (text.isNotBlank()) {
                        dispatchOffJnaThread(callbackExecutor) {
                            handleFrame(
                                environmentId = environmentId,
                                socketId = socketId,
                                epoch = attachmentEpoch.get(),
                                text = text,
                                onIngest = onIngest,
                                onSendRaw = onSendRaw,
                                onInboundFrame = onInboundFrame,
                            )
                        }
                    }
                    Unit
                }
                name == "onBinaryFrame" || name.startsWith("onBinaryFrame-") -> {
                    val socketId = args?.getOrNull(0)?.toString().orEmpty()
                    val data = args?.getOrNull(2) as? ByteArray
                    if (data != null && data.isNotEmpty()) {
                        val text = String(data, StandardCharsets.UTF_8)
                        if (text.isNotBlank()) {
                            dispatchOffJnaThread(callbackExecutor) {
                                handleFrame(
                                    environmentId = environmentId,
                                    socketId = socketId,
                                    epoch = attachmentEpoch.get(),
                                    text = text,
                                    onIngest = onIngest,
                                    onSendRaw = onSendRaw,
                                    onInboundFrame = onInboundFrame,
                                )
                            }
                        }
                    }
                    Unit
                }
                name == "onClose" || name.startsWith("onClose-") -> {
                    val event = args?.getOrNull(0)
                    if (event != null) {
                        val socketId = readString(event, "socketId")
                        val code = readInt(event, "code", 1006)
                        val reason = readString(event, "reason")
                        val clean = readBoolean(event, "clean", false)
                        val refusalReason = readNullableString(event, "refusalReason")
                        val error = readNullableString(event, "error")
                        val nowMs = System.currentTimeMillis()
                        dispatchOffJnaThread(callbackExecutor) {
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
                    Unit
                }
                else -> Unit
            }
        }
    }

    private fun dispatchOffJnaThread(executor: Executor, task: () -> Unit) {
        try {
            executor.execute(task)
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
        onIngest: (socketId: String, epoch: Long, text: String, nowMs: Long) -> Unit,
        onSendRaw: (socketId: String, payloadJson: String) -> Unit,
        onInboundFrame: (socketId: String, text: String) -> Unit,
    ) {
        if (text.isBlank()) return
        val topType = extractTopLevelFrameType(text)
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
