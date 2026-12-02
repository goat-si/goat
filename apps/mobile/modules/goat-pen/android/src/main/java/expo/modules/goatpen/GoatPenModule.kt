package expo.modules.goatpen

import android.net.Uri
import android.util.Base64
import expo.modules.kotlin.Promise
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.util.ArrayDeque
import java.util.UUID
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit
import mobile.Mobile
import org.json.JSONObject
import penbridge.Op
import penbridge.Pairing
import penbridge.Penbridge
import penbridge.Socket

private class SerialExecutor(private val delegate: Executor) : Executor {
  private val tasks = ArrayDeque<Runnable>()
  private var active: Runnable? = null

  @Synchronized
  override fun execute(command: Runnable) {
    tasks.offer(Runnable {
      try {
        command.run()
      } finally {
        scheduleNext()
      }
    })
    if (active == null) {
      scheduleNext()
    }
  }

  @Synchronized
  private fun scheduleNext() {
    val next = tasks.poll()
    active = next
    if (next != null) {
      delegate.execute(next)
    }
  }
}

class GoatPenModule : Module() {
  companion object {
    private const val BATCH_WINDOW_NS = 8_000_000L
    private const val MAX_BATCH_FRAMES = 64
    private const val MAX_BATCH_BYTES = 256 * 1024
  }

  private val lock = Any()
  private val sockets = mutableMapOf<String, Socket>()
  private val sendExecutors = mutableMapOf<String, SerialExecutor>()
  private val pairings = mutableMapOf<String, Pairing>()
  private val opens = mutableMapOf<String, Op>()
  private val readers = Executors.newCachedThreadPool()
  private val ioExecutor = Executors.newCachedThreadPool()
  private val batchScheduler = Executors.newSingleThreadScheduledExecutor()
  // Inbound frame coalescing state; accessed exclusively on `batchScheduler`.
  private val pendingTextsById = mutableMapOf<String, MutableList<String>>()
  private val pendingBytesById = mutableMapOf<String, Int>()
  private val flushFutureById = mutableMapOf<String, ScheduledFuture<*>>()
  private val lastEmitNsById = mutableMapOf<String, Long>()
  private var destroyed = false
  private fun decode(s: String): ByteArray = Base64.decode(s, Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)
  private fun encode(b: ByteArray): String = Base64.encodeToString(b, Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)
  private fun makeIdentity(secret: ByteArray) = Penbridge.makeIdentity(secret)
  private data class Target(val id: mobile.Identity, val node: mobile.Node, val service: String, val timeout: Long)
  // penbridge.RefusedCode (4401) and penbridge.OverCapCode (4430) start the message of those open failures.
  private fun openCode(e: Exception) = when {
    e.message?.startsWith("ERR_PEN_REFUSED: ") == true -> "ERR_PEN_REFUSED"
    e.message?.startsWith("ERR_PEN_OVER_CAP: ") == true -> "ERR_PEN_OVER_CAP"
    else -> "ERR_PEN_OPEN"
  }
  private fun normalizeFilePath(raw: String): String =
    if (raw.startsWith("file://")) Uri.parse(raw).path ?: raw else raw
  private fun encodeHeaders(raw: Any?): String {
    if (raw == null) return ""
    val map = raw as? Map<*, *> ?: error("invalid headers")
    if (map.isEmpty()) return ""
    val obj = JSONObject()
    for ((k, v) in map) {
      if (k !is String || v !is String) error("invalid header entry")
      obj.put(k, v)
    }
    return obj.toString()
  }
  private fun decodeHeaders(json: String): Map<String, String> {
    if (json.isBlank()) return emptyMap()
    val obj = JSONObject(json)
    val result = mutableMapOf<String, String>()
    val keys = obj.keys()
    while (keys.hasNext()) {
      val key = keys.next()
      result[key] = obj.optString(key, "")
    }
    return result
  }
  private fun target(options: Map<String, Any>): Target {
    val identity = makeIdentity(decode(options["noiseKey"] as String))
    val node = Mobile.newNode(options["nodeId"] as String, options["noisePub"] as String, (options["relays"] as List<*>).joinToString("\n"))
    return Target(identity, node, options["service"] as String, (options["timeoutMs"] as Number).toLong())
  }
  override fun definition() = ModuleDefinition {
    Name("GoatPen")
    Events("onSocketMessage", "onSocketMessages", "onSocketClose")
    AsyncFunction("allowedRelays") { Mobile.allowedRelays().split("\n").filter { it.isNotEmpty() } }
    AsyncFunction("newIdentity") {
      val key = Penbridge.newNoiseKey()
      mapOf("noiseKey" to encode(key), "noisePub" to makeIdentity(key).noisePub())
    }
    AsyncFunction("noisePubFromKey") { key: String -> makeIdentity(decode(key)).noisePub() }
    AsyncFunction("cancelOpen") { requestId: String -> synchronized(lock) { opens[requestId] }?.cancel(); Unit }
    AsyncFunction("pair") { options: Map<String, Any>, promise: Promise ->
      val requestId = options["requestId"] as String
      val op = Penbridge.newOp()
      synchronized(lock) { check(!destroyed && requestId.isNotEmpty() && !opens.containsKey(requestId)); opens[requestId] = op }
      ioExecutor.execute {
        try {
          val target = target(options)
          val stream = op.openPairing(target.id, target.node, target.service, decode(options["inviteSecret"] as String), target.timeout)
          // Read the hash before registering, as Swift does: a missing hash closes the stream instead of leaving it in the map.
          val hash = stream.handshakeHash()
          if (hash == null || hash.size != 32) { stream.close(); error("invalid Pen handshake hash") }
          val id = UUID.randomUUID().toString()
          synchronized(lock) { if (destroyed) { stream.close(); error("module destroyed") }; pairings[id] = stream }
          synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) }
          promise.resolve(mapOf("pairingId" to id, "code" to stream.code(), "sas" to stream.sas(), "handshakeHash" to encode(hash)))
        } catch (e: Exception) {
          synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) }
          promise.reject(openCode(e), e.message, e)
        }
        finally { synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) } }
      }
    }
    AsyncFunction("pairRequest") { id: String, method: String, path: String, body: String, timeout: Int, promise: Promise ->
      val pairing = synchronized(lock) { pairings[id] }
      if (pairing == null) {
        promise.reject("ERR_PEN_PAIR_REQUEST", "unknown pairing", null)
        return@AsyncFunction
      }
      ioExecutor.execute {
        try {
          val response = pairing.request(method, path, body, timeout.toLong())
          promise.resolve(mapOf("status" to response.status(), "body" to response.body()))
        } catch (e: Exception) {
          promise.reject("ERR_PEN_PAIR_REQUEST", e.message ?: "pair request failed", e)
        }
      }
    }
    AsyncFunction("closePairing") { id: String, promise: Promise ->
      val pairing = synchronized(lock) { pairings.remove(id) }
      if (pairing == null) {
        promise.resolve(null)
        return@AsyncFunction
      }
      ioExecutor.execute {
        try {
          pairing.close()
          promise.resolve(null)
        } catch (e: Exception) {
          promise.reject("ERR_PEN_CLOSE_PAIRING", e.message ?: "close pairing failed", e)
        }
      }
    }
    AsyncFunction("openSocket") { options: Map<String, Any>, promise: Promise ->
      val requestId = options["requestId"] as String
      val op = Penbridge.newOp()
      synchronized(lock) { check(!destroyed && requestId.isNotEmpty() && !opens.containsKey(requestId)); opens[requestId] = op }
      ioExecutor.execute {
        try {
          val target = target(options)
          val socket = op.openSocket(target.id, target.node, target.service, options["path"] as String, target.timeout)
          val id = UUID.randomUUID().toString()
          synchronized(lock) {
            if (destroyed) { socket.close(1000, "destroyed"); error("module destroyed") }
            sockets[id] = socket
            sendExecutors[id] = SerialExecutor(ioExecutor)
          }
          readers.execute { read(socket, id) }
          synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) }
          promise.resolve(id)
        } catch (e: Exception) {
          synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) }
          promise.reject(openCode(e), e.message, e)
        }
        finally { synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) } }
      }
    }
    AsyncFunction("sendText") { id: String, text: String, promise: Promise ->
      val pair = synchronized(lock) {
        val sock = sockets[id]
        val exec = sendExecutors[id]
        if (sock != null && exec != null) sock to exec else null
      }
      if (pair == null) {
        promise.reject("ERR_PEN_SEND", "unknown socket", null)
        return@AsyncFunction
      }
      val (socket, sendExec) = pair
      sendExec.execute {
        try {
          socket.sendText(text)
          promise.resolve(null)
        } catch (e: Exception) {
          promise.reject("ERR_PEN_SEND", e.message ?: "send failed", e)
        }
      }
    }
    AsyncFunction("closeSocket") { id: String, code: Int, reason: String, promise: Promise ->
      val socket = synchronized(lock) {
        sendExecutors.remove(id)
        sockets.remove(id)
      }
      if (socket == null) {
        promise.resolve(null)
        return@AsyncFunction
      }
      ioExecutor.execute {
        try {
          socket.close(code.toLong(), reason)
          promise.resolve(null)
        } catch (e: Exception) {
          promise.reject("ERR_PEN_CLOSE", e.message ?: "close failed", e)
        }
      }
    }
    AsyncFunction("fetchToSink") { options: Map<String, Any>, promise: Promise ->
      val requestId = options["requestId"] as String
      val op = Penbridge.newOp()
      synchronized(lock) { check(!destroyed && requestId.isNotEmpty() && !opens.containsKey(requestId)); opens[requestId] = op }
      ioExecutor.execute {
        try {
          val target = target(options)
          val method = (options["method"] as? String) ?: "GET"
          val path = options["path"] as String
          val headersJson = encodeHeaders(options["headers"])
          val sinkPath = normalizeFilePath(options["sinkPath"] as String)
          val maxBytes = (options["maxBytes"] as? Number)?.toLong() ?: 0L
          val result = op.fetchToSink(target.id, target.node, target.service, method, path, headersJson, sinkPath, maxBytes, target.timeout)
          synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) }
          promise.resolve(mapOf(
            "status" to result.status(),
            "headers" to decodeHeaders(result.headersJSON()),
            "contentType" to result.contentType(),
            "bytesWritten" to result.bytesWritten(),
          ))
        } catch (e: Exception) {
          synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) }
          promise.reject(openCode(e), e.message, e)
        }
        finally { synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) } }
      }
    }
    AsyncFunction("upload") { options: Map<String, Any>, promise: Promise ->
      val requestId = options["requestId"] as String
      val op = Penbridge.newOp()
      synchronized(lock) { check(!destroyed && requestId.isNotEmpty() && !opens.containsKey(requestId)); opens[requestId] = op }
      ioExecutor.execute {
        try {
          val target = target(options)
          val method = (options["method"] as? String) ?: "POST"
          val path = options["path"] as String
          val headersJson = encodeHeaders(options["headers"])
          val sourcePath = options["sourcePath"] as? String
          val result = if (sourcePath != null) {
            op.uploadFile(target.id, target.node, target.service, method, path, headersJson, normalizeFilePath(sourcePath), target.timeout)
          } else {
            val payload = when {
              options["bodyBase64"] is String -> Base64.decode(options["bodyBase64"] as String, Base64.DEFAULT)
              options["bodyText"] is String -> (options["bodyText"] as String).toByteArray(Charsets.UTF_8)
              else -> ByteArray(0)
            }
            op.uploadBytes(target.id, target.node, target.service, method, path, headersJson, payload, target.timeout)
          }
          synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) }
          promise.resolve(mapOf(
            "status" to result.status(),
            "headers" to decodeHeaders(result.headersJSON()),
            "contentType" to result.contentType(),
            "body" to result.body(),
          ))
        } catch (e: Exception) {
          synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) }
          promise.reject(openCode(e), e.message, e)
        }
        finally { synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) } }
      }
    }
    OnDestroy {
      val all = synchronized(lock) {
        destroyed = true
        opens.values.forEach { it.cancel() }
        opens.clear()
        sendExecutors.clear()
        val result = sockets.values.toList() to pairings.values.toList()
        sockets.clear()
        pairings.clear()
        result
      }
      runCatching {
        batchScheduler.execute {
          flushFutureById.values.forEach { it.cancel(false) }
          flushFutureById.clear()
          pendingTextsById.clear()
          pendingBytesById.clear()
          lastEmitNsById.clear()
        }
      }
      batchScheduler.shutdown()
      ioExecutor.execute {
        all.first.forEach { runCatching { it.close(1001, "module destroyed") } }
        all.second.forEach { runCatching { it.close() } }
      }
      readers.shutdown()
      ioExecutor.shutdown()
    }
  }

  private fun isDestroyed(): Boolean = synchronized(lock) { destroyed }

  private fun utf8ByteLength(text: String): Int {
    var bytes = 0
    var i = 0
    val len = text.length
    while (i < len) {
      val code = text[i].code
      when {
        code < 0x80 -> bytes += 1
        code < 0x800 -> bytes += 2
        code in 0xD800..0xDBFF && i + 1 < len && text[i + 1].code in 0xDC00..0xDFFF -> {
          bytes += 4
          i += 1
        }
        else -> bytes += 3
      }
      i += 1
    }
    return bytes
  }

  private fun enqueueMessage(id: String, text: String) {
    val byteCount = utf8ByteLength(text)
    runCatching {
      batchScheduler.execute {
        if (isDestroyed()) return@execute
        val nowNs = System.nanoTime()
        val lastNs = lastEmitNsById[id] ?: 0L
        if (!pendingTextsById.containsKey(id) && (lastNs == 0L || nowNs - lastNs >= BATCH_WINDOW_NS)) {
          lastEmitNsById[id] = nowNs
          sendEvent("onSocketMessage", mapOf("socketId" to id, "text" to text))
          return@execute
        }
        val texts = pendingTextsById.getOrPut(id) { ArrayList() }
        texts.add(text)
        val nextBytes = (pendingBytesById[id] ?: 0) + byteCount
        pendingBytesById[id] = nextBytes
        if (texts.size >= MAX_BATCH_FRAMES || nextBytes >= MAX_BATCH_BYTES) {
          flushPendingOnBatchThread(id)
          return@execute
        }
        if (!flushFutureById.containsKey(id)) {
          flushFutureById[id] = batchScheduler.schedule(
            { flushPendingOnBatchThread(id) },
            8L,
            TimeUnit.MILLISECONDS,
          )
        }
      }
    }
  }

  // Must only run on `batchScheduler`, guaranteeing strict FIFO delivery before close.
  private fun flushPendingOnBatchThread(id: String) {
    flushFutureById.remove(id)?.cancel(false)
    pendingBytesById.remove(id)
    val texts = pendingTextsById.remove(id)
    if (texts == null || texts.isEmpty() || isDestroyed()) return
    lastEmitNsById[id] = System.nanoTime()
    emitBatch(id, texts)
  }

  private fun flushAndClearBatch(id: String) {
    runCatching {
      batchScheduler.submit {
        flushPendingOnBatchThread(id)
        lastEmitNsById.remove(id)
      }.get()
    }
  }

  private fun emitBatch(id: String, texts: List<String>) {
    if (texts.size == 1) {
      sendEvent("onSocketMessage", mapOf("socketId" to id, "text" to texts[0]))
    } else {
      sendEvent("onSocketMessages", mapOf("socketId" to id, "texts" to texts))
    }
  }

  private fun read(socket: Socket, id: String) {
    try {
      while (true) enqueueMessage(id, socket.recvText())
    } catch (e: Exception) {
      flushAndClearBatch(id)
      val message = e.message ?: "socket failed"
      val fields = message.split(":", limit = 3)
      val code = if (fields.size == 3 && fields[0] == "closed") fields[1].toIntOrNull() else null
      val event = mutableMapOf<String, Any>("socketId" to id, "code" to (code ?: 1006), "reason" to if (code != null) fields[2] else "", "clean" to (code != null))
      if (code == null) event["error"] = message
      val dead = synchronized(lock) {
        sockets.remove(id)
        sendExecutors.remove(id)
        destroyed
      }
      if (!dead) sendEvent("onSocketClose", event)
    }
  }
}
