package si.goat.mobile.features.voice.live

import java.io.BufferedOutputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.EOFException
import java.io.IOException
import java.net.Socket
import java.security.SecureRandom
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.transform
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.*

private const val MAX_CONTROL_PAYLOAD_BYTES = 125
private const val INCOMING_FRAME_BUFFER_CAPACITY = 128
private const val MAX_PENDING_RUST_AUDIO_CHUNKS = 64
private const val OP_CONTINUATION = 0x0
private const val OP_TEXT = 0x1
private const val OP_BINARY = 0x2
private const val OP_CLOSE = 0x8
private const val OP_PING = 0x9
private const val OP_PONG = 0xA

internal fun isValidLiveVoicePcm16Chunk(pcm16Bytes: ByteArray): Boolean {
    if (pcm16Bytes.isEmpty() || pcm16Bytes.size % 2 != 0 || pcm16Bytes.size > LIVE_V2_PCM_CHUNK_MAX_BYTES) return false
    return DirectWave19BinaryWsAndPushUniFfi.penValidateLiveVoicePcm16(pcm16Bytes)?.let { it > 0 } ?: true
}

/**
 * R-19D Rust FFI-backed [LiveVoiceWebSocketConnection] delegating binary PCM16 framing, chunking,
 * barge-in cut suppression, and JSON control validation to [RustLiveVoiceV2TransportBinding].
 *
 * Projects Rust `LiveVoiceTransitionResult` + `snapshotJson()` envelopes into canonical v2
 * `LiveV2ServerFrame` JSON so [LiveVoiceV2StateHolder] receives phase/caption/snapshot/error/close
 * events and `activeOutputGeneration` seamlessly without dropping downlink PCM16 audio.
 */
internal class RustLiveVoiceV2WsConnection(
    private val binding: RustLiveVoiceV2TransportBinding,
    private val initialBinding: LiveV2Binding? = null,
    private val onBargeInCutCallback: ((String?) -> Unit)? = null,
    private val onEnvelopeCallback: ((FfiLiveVoiceEnvelope) -> Unit)? = null,
) : LiveVoiceWebSocketConnection {
    private class QueuedFrame(val frame: LiveVoiceWsFrame, val audioEpoch: Long = 0L)

    /** The Rust session names open approvals by id only and drops the cards themselves. */
    override val showsWork: Boolean get() = false

    private val closed = AtomicBoolean(false)
    private val handleDisposed = AtomicBoolean(false)
    private val terminalEmitted = AtomicBoolean(false)
    private val pendingAudio = AtomicInteger(0)
    private val currentAudioEpoch = AtomicLong(0L)
    private val projectedSeq = AtomicLong(0L)
    private val incomingChannel = Channel<QueuedFrame>(capacity = Channel.UNLIMITED)

    internal val openReady = CompletableDeferred<Unit>()

    override val incomingFrames: Flow<LiveVoiceWsFrame> = incomingChannel.receiveAsFlow().transform { queued ->
        if (queued.frame is LiveVoiceWsFrame.BinaryAudio) {
            pendingAudio.updateAndGet { (it - 1).coerceAtLeast(0) }
            if (queued.audioEpoch < currentAudioEpoch.get()) return@transform
        }
        emit(queued.frame)
    }

    internal val listener: RustLiveVoiceV2TransportListener = object : RustLiveVoiceV2TransportListener {
        override fun onOpen(path: String) {
            openReady.complete(Unit)
        }

        override fun onAudioDownlink(chunk: RustLiveVoiceAudioChunk) {
            if (closed.get() || chunk.pcm16.isEmpty()) return
            val epoch = currentAudioEpoch.get()
            if (pendingAudio.incrementAndGet() > MAX_PENDING_RUST_AUDIO_CHUNKS) {
                pendingAudio.decrementAndGet()
                return
            }
            if (!incomingChannel.trySend(QueuedFrame(LiveVoiceWsFrame.BinaryAudio(chunk.pcm16), epoch)).isSuccess) {
                pendingAudio.decrementAndGet()
            }
        }

        override fun onEvent(envelope: FfiLiveVoiceEnvelope) {
            if (closed.get()) return
            onEnvelopeCallback?.invoke(envelope)
            val parsed = runCatching { JSONObject(envelope.payloadJson) }.getOrNull()
            if (parsed != null && parsed.optInt("v", 0) == 2) {
                parsed.optLong("seq", 0L).takeIf { it > 0L }?.let { seq ->
                    projectedSeq.updateAndGet { cur -> maxOf(cur, seq) }
                }
                incomingChannel.trySend(QueuedFrame(LiveVoiceWsFrame.Text(envelope.payloadJson)))
                return
            }
            for (projected in projectRustEnvelopeToV2Frames(envelope)) {
                incomingChannel.trySend(QueuedFrame(LiveVoiceWsFrame.Text(projected)))
            }
        }

        override fun onBargeInCut(outputGeneration: String?) {
            currentAudioEpoch.incrementAndGet()
            onBargeInCutCallback?.invoke(outputGeneration)
        }

        override fun onClose(event: RustLiveVoiceTransportClose) {
            closed.set(true)
            if (!openReady.isCompleted) {
                val unauthorized = event.code == 4401 || !event.refusalReason.isNullOrBlank()
                openReady.completeExceptionally(
                    LiveVoiceV2Error(
                        code = if (unauthorized) LiveV2ErrorCode.NOT_ALLOWED else LiveV2ErrorCode.DISCONNECTED,
                        recoverable = !unauthorized,
                        detail = event.reason.ifBlank { "Live Voice WebSocket closed before open (${event.code})." },
                    ),
                )
            }
            disposeHandleOnce()
            emitTerminalClose(event.code, event.reason)
        }
    }

    private fun projectRustEnvelopeToV2Frames(envelope: FfiLiveVoiceEnvelope): List<String> {
        val snap = runCatching { JSONObject(binding.snapshotJson().payloadJson) }.getOrNull()
        val bObj = snap?.optJSONObject("binding")
        val sid = bObj?.optStringOrNull("sessionId") ?: initialBinding?.sessionId ?: return emptyList()
        val epoch = bObj?.optStringOrNull("epoch") ?: initialBinding?.epoch ?: return emptyList()
        val scopeRev = bObj?.optLong("scopeRevision", initialBinding?.scopeRevision ?: 0L) ?: initialBinding?.scopeRevision ?: 0L
        fun nextSeq(): Long = projectedSeq.incrementAndGet()
        fun wrapWithSeq(seq: Long, payload: JSONObject): String = JSONObject()
            .put("v", 2).put("sessionId", sid).put("epoch", epoch)
            .put("seq", seq).put("scopeRevision", scopeRev).put("payload", payload).toString()
        fun wrap(payload: JSONObject): String = wrapWithSeq(nextSeq(), payload)

        if (envelope.state == RustLiveVoiceState.ENDED) {
            val code = LiveV2ErrorCode.fromWire(snap?.optStringOrNull("endReason")) ?: LiveV2ErrorCode.USER_END
            return listOf(wrap(JSONObject().put("kind", "closed").put("code", code.wireValue).put("recoverable", false)))
        }
        if (envelope.state == RustLiveVoiceState.FAILED) {
            val code = LiveV2ErrorCode.fromWire(snap?.optStringOrNull("errorCode")) ?: LiveV2ErrorCode.PROVIDER_ERROR
            return listOf(wrap(JSONObject().put("kind", "error").put("code", code.wireValue).put("recoverable", false)))
        }
        val frames = ArrayList<String>(2)
        val activeGen = snap?.optStringOrNull("activeOutputGeneration")
        val turns = snap?.optJSONArray("transcriptTurns")
        if (turns != null && turns.length() > 0) {
            val active = JSONArray(); val finals = JSONArray(); val gens = JSONArray()
            for (i in maxOf(0, turns.length() - LIVE_V2_MAX_CARDS) until turns.length()) {
                val t = turns.optJSONObject(i) ?: continue
                val role = LiveV2Role.fromWire(t.optStringOrNull("role"))?.wireValue ?: continue
                val text = t.optStringOrNull("text") ?: continue
                val turnId = t.optStringOrNull("turnId")?.ifBlank { null } ?: "turn-${i + 1}"
                val segId = t.optStringOrNull("segmentId")?.ifBlank { null } ?: "seg-${i + 1}"
                val utteranceId = t.optStringOrNull("utteranceId")?.ifBlank { null } ?: segId
                val isFinal = t.optBoolean("finalized", t.optBoolean("isFinal", false))
                val interrupted = t.optBoolean("interrupted", false)
                val op = when {
                    interrupted && role == LiveV2Role.ASSISTANT.wireValue -> LiveV2CaptionOp.INTERRUPT.wireValue
                    isFinal || interrupted -> LiveV2CaptionOp.FINAL.wireValue
                    else -> LiveV2CaptionOp.REPLACE.wireValue
                }
                val rev = (t.optLong("rev", 0L).takeIf { it > 0L } ?: maxOf(1L, envelope.revision)).coerceAtMost(0xFFFFFFFFL)
                val cap = JSONObject()
                    .put("turnId", turnId).put("segmentId", segId).put("utteranceId", utteranceId)
                    .put("role", role).put("op", op).put("rev", rev).put("text", text)
                t.optStringOrNull("outputGeneration")?.ifBlank { null }?.let { cap.put("outputGeneration", it) }
                val seg = JSONObject().put("firstSeq", i + 1).put("caption", cap)
                if (isFinal || interrupted) finals.put(seg) else active.put(seg)
            }
            if (activeGen != null) {
                gens.put(JSONObject().put("turnId", "turn-${maxOf(1L, snap.optLong("activeTurnId", 1L))}").put("outputGeneration", activeGen).put("cut", snap.optBoolean("cutActive", false)))
            }
            val snapSeq = nextSeq()
            frames += wrapWithSeq(
                snapSeq,
                JSONObject().put("kind", "snapshot").put("throughSeq", snapSeq).put("activeSegments", active).put("recentFinals", finals).put("generations", gens),
            )
        }
        val muted = snap?.optBoolean("muted", false) == true
        val inputPhase = if (muted) "muted" else "listening"
        val outputPhase = when (envelope.state) {
            RustLiveVoiceState.SPEAKING -> "playing"
            RustLiveVoiceState.THINKING -> "thinking"
            RustLiveVoiceState.INTERRUPTED -> "cut"
            else -> "idle"
        }
        val phase = JSONObject()
            .put("kind", "phase")
            .put("turnId", "turn-${maxOf(1L, snap?.optLong("activeTurnId", 1L) ?: 1L)}")
            .put("input", inputPhase).put("output", outputPhase)
        if (activeGen != null) phase.put("outputGeneration", activeGen)
        frames += wrap(phase)
        return frames
    }

    override suspend fun sendText(payload: String): Boolean =
        if (closed.get() || payload.toByteArray(Charsets.UTF_8).size > LIVE_V2_CLIENT_MAX_BYTES) false
        else try { binding.sendControlJson(payload); true } catch (_: Throwable) { false }

    override suspend fun sendAudio(pcm16Bytes: ByteArray): Boolean =
        if (closed.get() || !isValidLiveVoicePcm16Chunk(pcm16Bytes)) false
        else try { binding.sendPcm16Uplink(pcm16Bytes) >= 0 } catch (_: Throwable) { false }

    fun triggerBargeIn(reason: String? = null): FfiLiveVoiceEnvelope = binding.triggerBargeIn(reason)
    fun setMuted(muted: Boolean): FfiLiveVoiceEnvelope = binding.setMuted(muted)
    fun onAppBackgrounded(): FfiLiveVoiceEnvelope = binding.onAppBackgrounded()
    fun stats(): RustLiveVoiceTransportStats = binding.stats()

    override suspend fun close(code: Int, reason: String) {
        val firstClose = closed.compareAndSet(false, true)
        if (firstClose) runCatching { binding.endSession(reason) }
        disposeHandleOnce()
        if (!openReady.isCompleted) openReady.cancel()
        if (firstClose) emitTerminalClose(code, reason)
    }

    private fun disposeHandleOnce() {
        if (handleDisposed.compareAndSet(false, true)) runCatching { binding.close() }
    }

    private fun emitTerminalClose(code: Int, reason: String) {
        if (terminalEmitted.compareAndSet(false, true)) {
            incomingChannel.trySend(QueuedFrame(LiveVoiceWsFrame.Closed(code, reason)))
            incomingChannel.close()
        }
    }
}

/** Full-duplex RFC 6455 binary + text WebSocket connection backing direct-host [SocketVoiceWsTransport]. */
internal class SocketVoiceWsConnection(
    private val socket: Socket,
    private val input: DataInputStream,
    private val output: BufferedOutputStream,
    private val ioDispatcher: CoroutineDispatcher,
    private val random: SecureRandom,
) : LiveVoiceWebSocketConnection {
    private val writeLock = Any()
    private val closed = AtomicBoolean(false)
    private val terminalEmitted = AtomicBoolean(false)
    private val scope = CoroutineScope(SupervisorJob() + ioDispatcher)
    private val incomingChannel = Channel<LiveVoiceWsFrame>(capacity = INCOMING_FRAME_BUFFER_CAPACITY)
    private val readerJob: Job = scope.launch { runReadLoop() }

    override val incomingFrames: Flow<LiveVoiceWsFrame> = incomingChannel.receiveAsFlow()
    override suspend fun sendText(payload: String): Boolean = payload.toByteArray(Charsets.UTF_8).let { it.size <= LIVE_V2_CLIENT_MAX_BYTES && sendFrame(OP_TEXT, it) }
    override suspend fun sendAudio(pcm16Bytes: ByteArray): Boolean = isValidLiveVoicePcm16Chunk(pcm16Bytes) && sendFrame(OP_BINARY, pcm16Bytes)

    override suspend fun close(code: Int, reason: String) {
        if (!closed.compareAndSet(false, true)) return
        withContext(NonCancellable + ioDispatcher) {
            try { runCatching { writeFrameLocked(OP_CLOSE, encodeClosePayload(code, reason)) } } finally {
                runCatching { socket.close() }
                if (terminalEmitted.compareAndSet(false, true)) {
                    incomingChannel.trySend(LiveVoiceWsFrame.Closed(code, reason)); incomingChannel.close()
                }
                readerJob.cancel(); scope.cancel()
            }
        }
    }

    private suspend fun sendFrame(opcode: Int, payload: ByteArray): Boolean =
        if (closed.get()) false else withContext(ioDispatcher) { try { writeFrameLocked(opcode, payload); true } catch (_: IOException) { false } }

    private fun writeFrameLocked(opcode: Int, payload: ByteArray) = synchronized(writeLock) {
        val mask = ByteArray(4).also(random::nextBytes)
        val len = payload.size
        val hdr = if (len <= 125) 2 else if (len <= 0xFFFF) 4 else 10
        val frame = ByteArray(hdr + 4 + len)
        frame[0] = (0x80 or (opcode and 0x0F)).toByte()
        when {
            len <= 125 -> frame[1] = (0x80 or len).toByte()
            len <= 0xFFFF -> { frame[1] = (0x80 or 126).toByte(); frame[2] = ((len ushr 8) and 0xFF).toByte(); frame[3] = (len and 0xFF).toByte() }
            else -> { frame[1] = (0x80 or 127).toByte(); val l = len.toLong(); for (i in 0 until 8) frame[2 + i] = ((l ushr ((7 - i) * 8)) and 0xFFL).toByte() }
        }
        System.arraycopy(mask, 0, frame, hdr, 4)
        for (i in 0 until len) frame[hdr + 4 + i] = (payload[i].toInt() xor mask[i and 3].toInt()).toByte()
        output.write(frame); output.flush()
    }

    private suspend fun runReadLoop() {
        var fragOp: Int? = null; var fragBuf: ByteArrayOutputStream? = null
        try {
            while (!closed.get()) {
                val b0 = input.read(); val b1 = if (b0 != -1) input.read() else -1
                if (b0 == -1 || b1 == -1) { emitTerminalClose(1006, "eof"); return }
                val fin = (b0 and 0x80) != 0; val opcode = b0 and 0x0F
                if ((b0 and 0x70) != 0) { closeFromReader(1002, "unsupported_rsv"); return }
                if ((b1 and 0x80) != 0) { closeFromReader(1002, "masked_server_frame"); return }
                val len = when (val r = b1 and 0x7F) { 126 -> input.readUnsignedShort().toLong(); 127 -> input.readLong(); else -> r.toLong() }
                if ((opcode and 0x08) != 0 && (!fin || len > MAX_CONTROL_PAYLOAD_BYTES)) { closeFromReader(1002, "invalid_control_frame"); return }
                if (len < 0 || len > LIVE_V2_SERVER_MAX_BYTES.toLong()) { closeFromReader(1009, "frame_too_large"); return }
                val payload = ByteArray(len.toInt()).also { if (it.isNotEmpty()) input.readFully(it) }
                when (opcode) {
                    OP_PING -> if (!closed.get()) runCatching { writeFrameLocked(OP_PONG, payload) }
                    OP_PONG -> Unit
                    OP_CLOSE -> {
                        if (payload.size == 1) { closeFromReader(1002, "invalid_close_payload"); return }
                        val code = if (payload.size >= 2) ((payload[0].toInt() and 0xFF) shl 8) or (payload[1].toInt() and 0xFF) else 1000
                        val reason = if (payload.size > 2) String(payload, 2, payload.size - 2, Charsets.UTF_8) else ""
                        if (closed.compareAndSet(false, true)) { runCatching { writeFrameLocked(OP_CLOSE, encodeClosePayload(code, "")) }; runCatching { socket.close() } }
                        emitTerminalClose(code, reason); return
                    }
                    OP_TEXT, OP_BINARY -> {
                        if (fragOp != null) { closeFromReader(1002, "unexpected_data_frame"); return }
                        if (fin) deliver(opcode, payload) else { fragOp = opcode; fragBuf = ByteArrayOutputStream(payload.size).apply { write(payload) } }
                    }
                    OP_CONTINUATION -> {
                        val op = fragOp; val buf = fragBuf
                        if (op == null || buf == null) { closeFromReader(1002, "unexpected_continuation"); return }
                        if (buf.size() + payload.size > LIVE_V2_SERVER_MAX_BYTES) { closeFromReader(1009, "fragment_too_large"); return }
                        buf.write(payload)
                        if (fin) { val data = buf.toByteArray(); fragOp = null; fragBuf = null; deliver(op, data) }
                    }
                    else -> { closeFromReader(1002, "unknown_opcode"); return }
                }
            }
        } catch (_: EOFException) { emitTerminalClose(1006, "eof") }
        catch (err: IOException) { emitTerminalClose(1006, err.message?.take(64) ?: "io_error") }
        finally { closed.set(true); runCatching { socket.close() }; incomingChannel.close() }
    }

    private suspend fun deliver(opcode: Int, payload: ByteArray) {
        if (opcode == OP_TEXT) incomingChannel.send(LiveVoiceWsFrame.Text(payload.toString(Charsets.UTF_8)))
        else if (payload.isNotEmpty()) incomingChannel.trySend(LiveVoiceWsFrame.BinaryAudio(payload))
    }

    private suspend fun closeFromReader(code: Int, reason: String) {
        if (closed.compareAndSet(false, true)) { runCatching { writeFrameLocked(OP_CLOSE, encodeClosePayload(code, reason)) }; runCatching { socket.close() } }
        emitTerminalClose(code, reason)
    }

    private suspend fun emitTerminalClose(code: Int, reason: String) {
        if (terminalEmitted.compareAndSet(false, true)) { runCatching { incomingChannel.send(LiveVoiceWsFrame.Closed(code, reason)) }; incomingChannel.close() }
    }

    private fun encodeClosePayload(code: Int, reason: String): ByteArray {
        val raw = reason.toByteArray(Charsets.UTF_8)
        var end = minOf(raw.size, MAX_CONTROL_PAYLOAD_BYTES - 2)
        if (end < raw.size) while (end > 0 && (raw[end].toInt() and 0xC0) == 0x80) end--
        return ByteArray(2 + end).also { it[0] = ((code ushr 8) and 0xFF).toByte(); it[1] = (code and 0xFF).toByte(); if (end > 0) System.arraycopy(raw, 0, it, 2, end) }
    }
}
