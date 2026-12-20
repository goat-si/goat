package si.goat.mobile.core

import org.json.JSONObject
import si.goat.mobile.core.UniFFIReflectionSupport.readBoolean
import si.goat.mobile.core.UniFFIReflectionSupport.readInt
import si.goat.mobile.core.UniFFIReflectionSupport.readNullableString
import si.goat.mobile.core.UniFFIReflectionSupport.readString
import java.lang.reflect.Proxy
import java.nio.charset.StandardCharsets
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException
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
 * single-thread ordered JVM [callbackExecutor], returning immediately on the Rust/JNA thread with
 * ZERO synchronous Rust/JNA re-entry while preserving strict FIFO `onOpen -> frame -> onClose` order.
 */
internal object UniFFIPenSocketProxy {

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

    internal fun buildPongReplyIfPing(rawJson: String): String? {
        if (!rawJson.contains("\"ping\"")) return null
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
        val pong = buildPongReplyIfPing(text)
        if (pong != null) {
            runCatching { onSendRaw(socketId, pong) }
                .onFailure { err -> GoatCoreLog.w("Failed sending pong env=$environmentId socketId=$socketId", err) }
        }
        runCatching { onIngest(socketId, epoch, text, System.currentTimeMillis()) }
            .onFailure { err -> GoatCoreLog.w("Rust ingestRawFrame failed env=$environmentId", err) }
        runCatching { onInboundFrame(socketId, text) }
            .onFailure { err -> GoatCoreLog.w("Inbound HostFrame projection failed env=$environmentId", err) }
    }
}
