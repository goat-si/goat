package si.goat.pensocket

import expo.modules.kotlin.exception.CodedException
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import okhttp3.Interceptor
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import okio.ByteString.Companion.toByteString
import java.net.URI
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

class GoatPenSocketModule : Module() {
  private class SocketSlot {
    @Volatile
    var webSocket: WebSocket? = null
    val closed = AtomicBoolean(false)
    val batchLock = Any()
    val pendingFrames = ArrayList<Map<String, Any>>()
    var pendingBytes = 0
    var flushTask: ScheduledFuture<*>? = null
    var lastEmitNs = 0L
  }

  private val client: OkHttpClient = OkHttpClient.Builder()
    .followRedirects(false)
    .followSslRedirects(false)
    .pingInterval(0, TimeUnit.MILLISECONDS)
    // OkHttp's RealWebSocket rejects Sec-WebSocket-Extensions on the caller's Request,
    // then appends Sec-WebSocket-Extensions: permessage-deflate before executing the call.
    // Stripping it in an application interceptor prevents negotiating compression on the wire.
    .addInterceptor(
      Interceptor { chain ->
        val original = chain.request()
        val request =
          if (
            original.header("Upgrade").equals("websocket", ignoreCase = true) ||
            original.header("Sec-WebSocket-Extensions") != null
          ) {
            original.newBuilder().removeHeader("Sec-WebSocket-Extensions").build()
          } else {
            original
          }
        chain.proceed(request)
      },
    )
    .build()

  private companion object {
    private val LOOPBACK_HOSTS = setOf("127.0.0.1", "localhost", "::1", "[::1]")
    private const val BATCH_WINDOW_NS = 8_000_000L
    private const val BATCH_WINDOW_MS = 8L
    private const val MAX_BATCH_FRAMES = 64
    private const val MAX_BATCH_BYTES = 256 * 1024
  }

  private val sockets = ConcurrentHashMap<Int, SocketSlot>()
  private val batchScheduler = Executors.newSingleThreadScheduledExecutor { runnable ->
    Thread(runnable, "goat-pen-socket-batch").apply { isDaemon = true }
  }

  private fun enqueueMessage(id: Int, slot: SocketSlot, data: Any, binary: Boolean, byteCount: Int) {
    synchronized(slot.batchLock) {
      if (slot.closed.get() || sockets[id] !== slot) return
      val nowNs = System.nanoTime()
      if (slot.pendingFrames.isEmpty() && (slot.lastEmitNs == 0L || nowNs - slot.lastEmitNs >= BATCH_WINDOW_NS)) {
        slot.lastEmitNs = nowNs
        sendEvent("message", mapOf("id" to id, "data" to data, "binary" to binary))
        return
      }
      slot.pendingFrames.add(mapOf("data" to data, "binary" to binary))
      slot.pendingBytes += byteCount
      if (slot.pendingFrames.size >= MAX_BATCH_FRAMES || slot.pendingBytes >= MAX_BATCH_BYTES) {
        flushPendingLocked(id, slot, nowNs)
        return
      }
      if (slot.flushTask == null) {
        slot.flushTask = batchScheduler.schedule(
          { flushPending(id, slot) },
          BATCH_WINDOW_MS,
          TimeUnit.MILLISECONDS,
        )
      }
    }
  }

  private fun flushPending(id: Int, slot: SocketSlot) {
    synchronized(slot.batchLock) {
      // If closed concurrently, leave queued frames for the close/failure path to flush in order.
      if (slot.closed.get() || sockets[id] !== slot) return
      flushPendingLocked(id, slot, System.nanoTime())
    }
  }

  // Must be called while holding `slot.batchLock`.
  private fun flushPendingLocked(id: Int, slot: SocketSlot, nowNs: Long) {
    slot.flushTask?.cancel(false)
    slot.flushTask = null
    slot.pendingBytes = 0
    if (slot.pendingFrames.isEmpty()) return
    val frames = ArrayList(slot.pendingFrames)
    slot.pendingFrames.clear()
    slot.lastEmitNs = nowNs
    if (frames.size == 1) {
      val single = frames[0]
      sendEvent(
        "message",
        mapOf("id" to id, "data" to (single["data"] ?: ""), "binary" to (single["binary"] ?: false)),
      )
    } else {
      sendEvent("messages", mapOf("id" to id, "frames" to frames))
    }
  }

  // Must be called while holding `slot.batchLock`.
  private fun clearPendingLocked(slot: SocketSlot) {
    slot.flushTask?.cancel(false)
    slot.flushTask = null
    slot.pendingBytes = 0
    slot.pendingFrames.clear()
  }

  private fun clearPending(slot: SocketSlot) {
    synchronized(slot.batchLock) {
      clearPendingLocked(slot)
    }
  }

  override fun definition() = ModuleDefinition {
    Name("GoatPenSocket")

    Events("open", "message", "messages", "close", "error")

    Function("connect") { id: Int, url: String ->
      val uri = try {
        URI(url)
      } catch (_: Exception) {
        throw CodedException("InvalidUrl", "Invalid Pen WebSocket URL: $url", null)
      }
      val scheme = uri.scheme?.lowercase()
      val host = uri.host?.lowercase()
      if ((scheme != "wss" && scheme != "ws") || host.isNullOrEmpty()) {
        throw CodedException("InvalidUrl", "Invalid Pen WebSocket URL: $url", null)
      }
      if (scheme == "ws" && host !in LOOPBACK_HOSTS) {
        sockets.remove(id)?.let { previous ->
          previous.closed.set(true)
          clearPending(previous)
          previous.webSocket?.cancel()
        }
        val message = "Plaintext ws:// is only allowed for loopback hosts"
        client.dispatcher.executorService.execute {
          sendEvent("error", mapOf("id" to id, "message" to message))
          sendEvent("close", mapOf("id" to id, "code" to 1006, "reason" to message))
        }
        return@Function
      }

      val slot = SocketSlot()
      sockets.put(id, slot)?.let { previous ->
        previous.closed.set(true)
        clearPending(previous)
        previous.webSocket?.cancel()
      }

      val request = Request.Builder()
        .url(url)
        .build()

      val listener = object : WebSocketListener() {
        override fun onOpen(webSocket: WebSocket, response: Response) {
          if (slot.closed.get() || sockets[id] !== slot) return
          val negotiated = response.header("Sec-WebSocket-Extensions")
          if (!negotiated.isNullOrBlank()) {
            if (!slot.closed.compareAndSet(false, true)) return
            sockets.remove(id, slot)
            val reason = "unexpected websocket extension"
            webSocket.close(1002, reason)
            sendEvent("error", mapOf("id" to id, "message" to "$reason: $negotiated"))
            sendEvent("close", mapOf("id" to id, "code" to 1002, "reason" to reason))
            return
          }
          sendEvent("open", mapOf("id" to id, "extensions" to ""))
        }

        override fun onMessage(webSocket: WebSocket, text: String) {
          if (slot.closed.get() || sockets[id] !== slot) return
          enqueueMessage(id, slot, text, false, text.length)
        }

        override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
          if (slot.closed.get() || sockets[id] !== slot) return
          val array = bytes.toByteArray()
          enqueueMessage(id, slot, array, true, array.size)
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
          synchronized(slot.batchLock) {
            flushPendingLocked(id, slot, System.nanoTime())
            sendEvent("close", mapOf("id" to id, "code" to code, "reason" to reason))
          }
        }

        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
          if (!slot.closed.compareAndSet(false, true)) return
          sockets.remove(id, slot)
          val baseMessage = t.message ?: t.javaClass.simpleName
          val status = response?.code
          val message = if (status != null && status != 101) "$baseMessage (HTTP $status)" else baseMessage
          synchronized(slot.batchLock) {
            flushPendingLocked(id, slot, System.nanoTime())
            sendEvent("error", mapOf("id" to id, "message" to message))
            sendEvent("close", mapOf("id" to id, "code" to 1006, "reason" to message))
          }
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
          synchronized(slot.batchLock) {
            clearPendingLocked(slot)
            sendEvent("close", mapOf("id" to id, "code" to (code ?: 1006), "reason" to text))
          }
        }
        return@Function
      }
      try {
        if (!socket.close(code, text)) {
          if (slot.closed.compareAndSet(false, true)) {
            sockets.remove(id, slot)
            socket.cancel()
            synchronized(slot.batchLock) {
              clearPendingLocked(slot)
              sendEvent("close", mapOf("id" to id, "code" to code, "reason" to text))
            }
          }
        }
      } catch (_: IllegalArgumentException) {
        if (slot.closed.compareAndSet(false, true)) {
          sockets.remove(id, slot)
          socket.cancel()
          synchronized(slot.batchLock) {
            clearPendingLocked(slot)
            sendEvent("close", mapOf("id" to id, "code" to code, "reason" to text))
          }
        }
      }
    }

    OnDestroy {
      val active = sockets.values.toList()
      sockets.clear()
      for (slot in active) {
        slot.closed.set(true)
        clearPending(slot)
        slot.webSocket?.cancel()
      }
      batchScheduler.shutdownNow()
    }
  }
}
