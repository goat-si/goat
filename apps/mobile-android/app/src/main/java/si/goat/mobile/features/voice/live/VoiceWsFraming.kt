package si.goat.mobile.features.voice.live

import java.io.BufferedOutputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.EOFException
import java.io.IOException
import java.net.Socket
import java.security.SecureRandom
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private const val MAX_CONTROL_PAYLOAD_BYTES = 125
private const val INCOMING_FRAME_BUFFER_CAPACITY = 128

private const val OP_CONTINUATION = 0x0
private const val OP_TEXT = 0x1
private const val OP_BINARY = 0x2
private const val OP_CLOSE = 0x8
private const val OP_PING = 0x9
private const val OP_PONG = 0xA

/**
 * Full-duplex RFC 6455 binary + text WebSocket connection backing [SocketVoiceWsTransport].
 *
 * Guarantees:
 * - Client-to-server frames are always masked with fresh 4-byte [SecureRandom] keys.
 * - Server-to-client masked frames or 1-byte close payloads fail closed with protocol error `1002`.
 * - Control/transcript/snapshot JSON (`OP_TEXT`) and `Closed` frames deliver losslessly via
 *   suspending `incomingChannel.send()`.
 * - `close()` executes inside `NonCancellable` so cancelled Compose scopes never leak sockets or IO threads.
 */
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
    private val readerJob: Job

    override val incomingFrames: Flow<LiveVoiceWsFrame> = incomingChannel.receiveAsFlow()

    init {
        readerJob = scope.launch { runReadLoop() }
    }

    override suspend fun sendText(payload: String): Boolean {
        val bytes = payload.toByteArray(Charsets.UTF_8)
        if (bytes.size > LIVE_V2_CLIENT_MAX_BYTES) return false
        return sendFrame(OP_TEXT, bytes)
    }

    override suspend fun sendAudio(pcm16Bytes: ByteArray): Boolean {
        if (pcm16Bytes.isEmpty() || pcm16Bytes.size % 2 != 0 || pcm16Bytes.size > LIVE_V2_PCM_CHUNK_MAX_BYTES) {
            return false
        }
        return sendFrame(OP_BINARY, pcm16Bytes)
    }

    override suspend fun close(code: Int, reason: String) {
        if (!closed.compareAndSet(false, true)) return
        withContext(NonCancellable + ioDispatcher) {
            try {
                runCatching { writeFrameLocked(OP_CLOSE, encodeClosePayload(code, reason)) }
            } finally {
                runCatching { socket.close() }
                emitTerminalCloseNonBlocking(code, reason)
                readerJob.cancel()
                scope.cancel()
            }
        }
    }

    private suspend fun sendFrame(opcode: Int, payload: ByteArray): Boolean {
        if (closed.get()) return false
        return withContext(ioDispatcher) {
            try {
                writeFrameLocked(opcode, payload)
                true
            } catch (_: IOException) {
                false
            }
        }
    }

    private fun writeFrameLocked(opcode: Int, payload: ByteArray) {
        synchronized(writeLock) {
            val mask = ByteArray(4).also(random::nextBytes)
            val len = payload.size
            val headerLen = when {
                len <= 125 -> 2
                len <= 0xFFFF -> 4
                else -> 10
            }
            val frame = ByteArray(headerLen + 4 + len)
            frame[0] = (0x80 or (opcode and 0x0F)).toByte()
            var pos = 2
            when {
                len <= 125 -> frame[1] = (0x80 or len).toByte()
                len <= 0xFFFF -> {
                    frame[1] = (0x80 or 126).toByte()
                    frame[2] = ((len ushr 8) and 0xFF).toByte()
                    frame[3] = (len and 0xFF).toByte()
                    pos = 4
                }
                else -> {
                    frame[1] = (0x80 or 127).toByte()
                    val longLen = len.toLong()
                    for (i in 0 until 8) {
                        frame[2 + i] = ((longLen ushr ((7 - i) * 8)) and 0xFFL).toByte()
                    }
                    pos = 10
                }
            }
            System.arraycopy(mask, 0, frame, pos, 4)
            pos += 4
            for (i in 0 until len) {
                frame[pos + i] = (payload[i].toInt() xor mask[i and 3].toInt()).toByte()
            }
            output.write(frame)
            output.flush()
        }
    }

    private suspend fun runReadLoop() {
        var fragmentedOpcode: Int? = null
        var fragmentBuffer: ByteArrayOutputStream? = null
        try {
            while (!closed.get()) {
                val b0 = input.read()
                if (b0 == -1) {
                    emitTerminalClose(1006, "eof")
                    return
                }
                val b1 = input.read()
                if (b1 == -1) {
                    emitTerminalClose(1006, "eof")
                    return
                }
                val fin = (b0 and 0x80) != 0
                val rsv = b0 and 0x70
                val opcode = b0 and 0x0F
                if (rsv != 0) {
                    closeFromReader(1002, "unsupported_rsv")
                    return
                }
                val masked = (b1 and 0x80) != 0
                if (masked) {
                    closeFromReader(1002, "masked_server_frame")
                    return
                }
                val rawLen = b1 and 0x7F
                val payloadLen: Long = when (rawLen) {
                    126 -> input.readUnsignedShort().toLong()
                    127 -> input.readLong()
                    else -> rawLen.toLong()
                }
                val isControl = (opcode and 0x08) != 0
                if (isControl && (!fin || payloadLen > MAX_CONTROL_PAYLOAD_BYTES)) {
                    closeFromReader(1002, "invalid_control_frame")
                    return
                }
                if (payloadLen < 0 || payloadLen > LIVE_V2_SERVER_MAX_BYTES.toLong()) {
                    closeFromReader(1009, "frame_too_large")
                    return
                }
                val payload = ByteArray(payloadLen.toInt())
                if (payload.isNotEmpty()) {
                    input.readFully(payload)
                }
                when (opcode) {
                    OP_PING -> {
                        if (!closed.get()) {
                            runCatching { writeFrameLocked(OP_PONG, payload) }
                        }
                    }
                    OP_PONG -> Unit
                    OP_CLOSE -> {
                        if (payload.size == 1) {
                            closeFromReader(1002, "invalid_close_payload")
                            return
                        }
                        val (code, reason) = decodeClosePayload(payload)
                        if (closed.compareAndSet(false, true)) {
                            runCatching { writeFrameLocked(OP_CLOSE, encodeClosePayload(code, "")) }
                            runCatching { socket.close() }
                        }
                        emitTerminalClose(code, reason)
                        return
                    }
                    OP_TEXT, OP_BINARY -> {
                        if (fragmentedOpcode != null) {
                            closeFromReader(1002, "unexpected_data_frame")
                            return
                        }
                        if (fin) {
                            deliverDataFrame(opcode, payload)
                        } else {
                            fragmentedOpcode = opcode
                            fragmentBuffer = ByteArrayOutputStream(payload.size).apply { write(payload) }
                        }
                    }
                    OP_CONTINUATION -> {
                        val activeOpcode = fragmentedOpcode
                        val buffer = fragmentBuffer
                        if (activeOpcode == null || buffer == null) {
                            closeFromReader(1002, "unexpected_continuation")
                            return
                        }
                        if (buffer.size() + payload.size > LIVE_V2_SERVER_MAX_BYTES) {
                            closeFromReader(1009, "fragment_too_large")
                            return
                        }
                        buffer.write(payload)
                        if (fin) {
                            val combined = buffer.toByteArray()
                            fragmentedOpcode = null
                            fragmentBuffer = null
                            deliverDataFrame(activeOpcode, combined)
                        }
                    }
                    else -> {
                        closeFromReader(1002, "unknown_opcode")
                        return
                    }
                }
            }
        } catch (_: EOFException) {
            emitTerminalClose(1006, "eof")
        } catch (err: IOException) {
            emitTerminalClose(1006, err.message?.take(64) ?: "io_error")
        } finally {
            closed.set(true)
            runCatching { socket.close() }
            incomingChannel.close()
        }
    }

    private suspend fun deliverDataFrame(opcode: Int, payload: ByteArray) {
        when (opcode) {
            OP_TEXT -> incomingChannel.send(LiveVoiceWsFrame.Text(payload.toString(Charsets.UTF_8)))
            OP_BINARY -> if (payload.isNotEmpty()) {
                incomingChannel.trySend(LiveVoiceWsFrame.BinaryAudio(payload))
            }
        }
    }

    private suspend fun closeFromReader(code: Int, reason: String) {
        if (closed.compareAndSet(false, true)) {
            runCatching { writeFrameLocked(OP_CLOSE, encodeClosePayload(code, reason)) }
            runCatching { socket.close() }
        }
        emitTerminalClose(code, reason)
    }

    private suspend fun emitTerminalClose(code: Int, reason: String) {
        if (terminalEmitted.compareAndSet(false, true)) {
            runCatching { incomingChannel.send(LiveVoiceWsFrame.Closed(code, reason)) }
            incomingChannel.close()
        }
    }

    private fun emitTerminalCloseNonBlocking(code: Int, reason: String) {
        if (terminalEmitted.compareAndSet(false, true)) {
            incomingChannel.trySend(LiveVoiceWsFrame.Closed(code, reason))
            incomingChannel.close()
        }
    }

    private fun truncateUtf8Bytes(text: String, maxBytes: Int): ByteArray {
        val raw = text.toByteArray(Charsets.UTF_8)
        if (raw.size <= maxBytes) return raw
        var end = maxBytes
        while (end > 0 && (raw[end].toInt() and 0xC0) == 0x80) {
            end--
        }
        return raw.copyOf(end)
    }

    private fun encodeClosePayload(code: Int, reason: String): ByteArray {
        val reasonBytes = truncateUtf8Bytes(reason, MAX_CONTROL_PAYLOAD_BYTES - 2)
        val out = ByteArray(2 + reasonBytes.size)
        out[0] = ((code ushr 8) and 0xFF).toByte()
        out[1] = (code and 0xFF).toByte()
        if (reasonBytes.isNotEmpty()) {
            System.arraycopy(reasonBytes, 0, out, 2, reasonBytes.size)
        }
        return out
    }

    private fun decodeClosePayload(payload: ByteArray): Pair<Int, String> {
        if (payload.size < 2) return 1000 to ""
        val code = ((payload[0].toInt() and 0xFF) shl 8) or (payload[1].toInt() and 0xFF)
        val reason = if (payload.size > 2) {
            String(payload, 2, payload.size - 2, Charsets.UTF_8)
        } else {
            ""
        }
        return code to reason
    }
}
