package expo.modules.goatpen

import android.net.Uri
import android.util.Base64
import expo.modules.kotlin.Promise
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.util.UUID
import java.util.concurrent.Executors
import mobile.Mobile
import org.json.JSONObject
import penbridge.Op
import penbridge.Pairing
import penbridge.Penbridge
import penbridge.Socket

class GoatPenModule : Module() {
  private val lock = Any()
  private val sockets = mutableMapOf<String, Socket>()
  private val pairings = mutableMapOf<String, Pairing>()
  private val opens = mutableMapOf<String, Op>()
  private val readers = Executors.newCachedThreadPool()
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
    Events("onSocketMessage", "onSocketClose")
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
      readers.execute {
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
    AsyncFunction("pairRequest") { id: String, method: String, path: String, body: String, timeout: Int ->
      val pairing = synchronized(lock) { pairings[id] } ?: error("unknown pairing")
      val response = pairing.request(method, path, body, timeout.toLong())
      mapOf("status" to response.status(), "body" to response.body())
    }
    AsyncFunction("closePairing") { id: String -> synchronized(lock) { pairings.remove(id) }?.close(); Unit }
    AsyncFunction("openSocket") { options: Map<String, Any>, promise: Promise ->
      val requestId = options["requestId"] as String
      val op = Penbridge.newOp()
      synchronized(lock) { check(!destroyed && requestId.isNotEmpty() && !opens.containsKey(requestId)); opens[requestId] = op }
      readers.execute {
        try {
          val target = target(options)
          val socket = op.openSocket(target.id, target.node, target.service, options["path"] as String, target.timeout)
          val id = UUID.randomUUID().toString()
          synchronized(lock) { if (destroyed) { socket.close(1000, "destroyed"); error("module destroyed") }; sockets[id] = socket }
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
      val socket = synchronized(lock) { sockets[id] }
      if (socket == null) { promise.reject("ERR_PEN_SEND", "unknown socket", null); return@AsyncFunction }
      readers.execute {
        try { socket.sendText(text); promise.resolve(null) }
        catch (e: Exception) { promise.reject("ERR_PEN_SEND", e.message, e) }
      }
    }
    AsyncFunction("closeSocket") { id: String, code: Int, reason: String, promise: Promise ->
      val socket = synchronized(lock) { sockets[id] }
      if (socket == null) { promise.resolve(null); return@AsyncFunction }
      readers.execute {
        try { socket.close(code.toLong(), reason); promise.resolve(null) }
        catch (e: Exception) { promise.reject("ERR_PEN_CLOSE", e.message, e) }
      }
    }
    AsyncFunction("fetchToSink") { options: Map<String, Any>, promise: Promise ->
      val requestId = options["requestId"] as String
      val op = Penbridge.newOp()
      synchronized(lock) { check(!destroyed && requestId.isNotEmpty() && !opens.containsKey(requestId)); opens[requestId] = op }
      readers.execute {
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
      readers.execute {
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
      val all = synchronized(lock) { destroyed = true; opens.values.forEach { it.cancel() }; opens.clear(); val result = sockets.values.toList() to pairings.values.toList(); sockets.clear(); pairings.clear(); result }
      readers.execute { all.first.forEach { runCatching { it.close(1001, "module destroyed") } }; all.second.forEach { runCatching { it.close() } } }
      readers.shutdown()
    }
  }
  private fun read(socket: Socket, id: String) {
    try {
      while (true) sendEvent("onSocketMessage", mapOf("socketId" to id, "text" to socket.recvText()))
    } catch (e: Exception) {
      val message = e.message ?: "socket failed"
      val fields = message.split(":", limit = 3)
      val code = if (fields.size == 3 && fields[0] == "closed") fields[1].toIntOrNull() else null
      val event = mutableMapOf<String, Any>("socketId" to id, "code" to (code ?: 1006), "reason" to if (code != null) fields[2] else "", "clean" to (code != null))
      if (code == null) event["error"] = message
      val dead = synchronized(lock) { sockets.remove(id); destroyed }
      if (!dead) sendEvent("onSocketClose", event)
    }
  }
}
