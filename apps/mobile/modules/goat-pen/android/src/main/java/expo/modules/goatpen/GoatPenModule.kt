package expo.modules.goatpen

import android.util.Base64
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.util.UUID
import java.util.concurrent.Executors
import mobile.Mobile
import penbridge.Pairing
import penbridge.Penbridge
import penbridge.Socket

class GoatPenModule : Module() {
  private val lock = Any()
  private val sockets = mutableMapOf<String, Socket>()
  private val pairings = mutableMapOf<String, Pairing>()
  private val readers = Executors.newCachedThreadPool()
  private var destroyed = false
  private fun decode(s: String): ByteArray = Base64.decode(s, Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)
  private fun encode(b: ByteArray): String = Base64.encodeToString(b, Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)
  private fun makeIdentity(secret: ByteArray? = null) = Penbridge.makeIdentity(secret)
  private data class Target(val id: mobile.Identity, val node: mobile.Node, val service: String, val timeout: Long)
  private fun target(options: Map<String, Any>): Target {
    val identity = makeIdentity(decode(options["secret"] as String))
    val node = Mobile.newNode(options["nodeId"] as String, options["noisePub"] as String, (options["relays"] as List<*>).joinToString("\n"))
    return Target(identity, node, options["service"] as String, (options["timeoutMs"] as Number).toLong())
  }
  override fun definition() = ModuleDefinition {
    Name("GoatPen")
    Events("onSocketMessage", "onSocketClose")
    AsyncFunction("newIdentity") {
      val id = makeIdentity()
      mapOf("secret" to encode(id.secret()), "noisePub" to id.noisePub())
    }
    AsyncFunction("noisePubFromSecret") { secret: String -> makeIdentity(decode(secret)).noisePub() }
    AsyncFunction("pair") { options: Map<String, Any> ->
      val target = target(options)
      val stream = Penbridge.openPairing(target.id, target.node, target.service, decode(options["inviteSecret"] as String), target.timeout)
      val id = UUID.randomUUID().toString()
      synchronized(lock) { if (destroyed) { stream.close(); error("module destroyed") }; pairings[id] = stream }
      mapOf("pairingId" to id, "code" to stream.code(), "sas" to stream.sas())
    }
    AsyncFunction("pairRequest") { id: String, method: String, path: String, body: String, timeout: Int ->
      val pairing = synchronized(lock) { pairings[id] } ?: error("unknown pairing")
      val response = pairing.request(method, path, body, timeout.toLong())
      mapOf("status" to response.status(), "body" to response.body())
    }
    AsyncFunction("closePairing") { id: String -> synchronized(lock) { pairings.remove(id) }?.close(); Unit }
    AsyncFunction("openSocket") { options: Map<String, Any> ->
      val target = target(options)
      val socket = Penbridge.openSocket(target.id, target.node, target.service, options["path"] as String, target.timeout)
      val id = UUID.randomUUID().toString()
      synchronized(lock) { if (destroyed) { socket.close(1000, "destroyed"); error("module destroyed") }; sockets[id] = socket }
      readers.execute { read(socket, id) }
      id
    }
    AsyncFunction("sendText") { id: String, text: String ->
      val socket = synchronized(lock) { sockets[id] } ?: error("unknown socket")
      socket.sendText(text)
    }
    AsyncFunction("closeSocket") { id: String, code: Int, reason: String ->
      synchronized(lock) { sockets[id] }?.close(code.toLong(), reason); Unit
    }
    OnDestroy {
      val all = synchronized(lock) { destroyed = true; val result = sockets.values.toList() to pairings.values.toList(); sockets.clear(); pairings.clear(); result }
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
