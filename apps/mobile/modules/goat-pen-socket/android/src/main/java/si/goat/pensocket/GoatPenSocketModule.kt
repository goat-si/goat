package si.goat.pensocket

import expo.modules.kotlin.exception.CodedException
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import okio.ByteString.Companion.toByteString
import java.net.URI
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

class GoatPenSocketModule : Module() {
  private class SocketSlot {
    @Volatile
    var webSocket: WebSocket? = null
    val closed = AtomicBoolean(false)
  }

  private val client: OkHttpClient = OkHttpClient.Builder()
    .followRedirects(false)
    .followSslRedirects(false)
    .pingInterval(0, TimeUnit.MILLISECONDS)
    .build()

  private val sockets = ConcurrentHashMap<Int, SocketSlot>()

  override fun definition() = ModuleDefinition {
    Name("GoatPenSocket")

    Events("open", "message", "close", "error")

    Function("connect") { id: Int, url: String ->
      val uri = try {
        URI(url)
      } catch (_: Exception) {
        throw CodedException("InvalidUrl", "Invalid Pen WebSocket URL: $url", null)
      }
      val scheme = uri.scheme?.lowercase()
      if ((scheme != "wss" && scheme != "ws") || uri.host.isNullOrEmpty()) {
        throw CodedException("InvalidUrl", "Invalid Pen WebSocket URL: $url", null)
      }

      val slot = SocketSlot()
      sockets.put(id, slot)?.let { previous ->
        previous.closed.set(true)
        previous.webSocket?.cancel()
      }

      val request = Request.Builder()
        .url(url)
        // Explicitly setting Sec-WebSocket-Extensions prevents OkHttp from adding permessage-deflate.
        .header("Sec-WebSocket-Extensions", "")
        .build()

      val listener = object : WebSocketListener() {
        override fun onOpen(webSocket: WebSocket, response: Response) {
          if (slot.closed.get() || sockets[id] !== slot) return
          val extensions = response.header("Sec-WebSocket-Extensions") ?: ""
          sendEvent("open", mapOf("id" to id, "extensions" to extensions))
        }

        override fun onMessage(webSocket: WebSocket, text: String) {
          if (slot.closed.get() || sockets[id] !== slot) return
          sendEvent("message", mapOf("id" to id, "data" to text, "binary" to false))
        }

        override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
          if (slot.closed.get() || sockets[id] !== slot) return
          sendEvent("message", mapOf("id" to id, "data" to bytes.toByteArray(), "binary" to true))
        }

        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
          if (slot.closed.get() || sockets[id] !== slot) return
          try {
            webSocket.close(code, reason)
          } catch (_: IllegalArgumentException) {
            webSocket.cancel()
          }
        }

        override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
          if (!slot.closed.compareAndSet(false, true)) return
          sockets.remove(id, slot)
          sendEvent("close", mapOf("id" to id, "code" to code, "reason" to reason))
        }

        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
          if (!slot.closed.compareAndSet(false, true)) return
          sockets.remove(id, slot)
          val baseMessage = t.message ?: t.javaClass.simpleName
          val status = response?.code
          val message = if (status != null && status != 101) "$baseMessage (HTTP $status)" else baseMessage
          sendEvent("error", mapOf("id" to id, "message" to message))
          sendEvent("close", mapOf("id" to id, "code" to 1006, "reason" to message))
        }
      }

      val webSocket = client.newWebSocket(request, listener)
      slot.webSocket = webSocket
      if (slot.closed.get()) {
        webSocket.cancel()
      }
    }

    Function("sendBinary") { id: Int, bytes: ByteArray ->
      val socket = sockets[id]?.takeIf { !it.closed.get() }?.webSocket ?: return@Function
      socket.send(bytes.toByteString(0, bytes.size))
    }

    Function("sendText") { id: Int, text: String ->
      val socket = sockets[id]?.takeIf { !it.closed.get() }?.webSocket ?: return@Function
      socket.send(text)
    }

    Function("bufferedAmount") { id: Int ->
      sockets[id]?.takeIf { !it.closed.get() }?.webSocket?.queueSize() ?: 0L
    }

    Function("close") { id: Int, code: Int?, reason: String? ->
      val slot = sockets[id] ?: return@Function
      val socket = slot.webSocket
      val text = reason ?: ""
      if (code == null || socket == null) {
        if (slot.closed.compareAndSet(false, true)) {
          sockets.remove(id, slot)
          socket?.cancel()
          sendEvent("close", mapOf("id" to id, "code" to (code ?: 1006), "reason" to text))
        }
        return@Function
      }
      try {
        if (!socket.close(code, text)) {
          if (slot.closed.compareAndSet(false, true)) {
            sockets.remove(id, slot)
            socket.cancel()
            sendEvent("close", mapOf("id" to id, "code" to code, "reason" to text))
          }
        }
      } catch (_: IllegalArgumentException) {
        if (slot.closed.compareAndSet(false, true)) {
          sockets.remove(id, slot)
          socket.cancel()
          sendEvent("close", mapOf("id" to id, "code" to code, "reason" to text))
        }
      }
    }

    OnDestroy {
      val active = sockets.values.toList()
      sockets.clear()
      for (slot in active) {
        slot.closed.set(true)
        slot.webSocket?.cancel()
      }
    }
  }
}
