package expo.modules.goatpen

import java.util.concurrent.ConcurrentHashMap

/** What a native frame sink decided for one inbound text frame (PRD Part 12 P12-9). */
data class NativeFrameDecision(
  /** Queue the frame for JavaScript, as every frame is without a sink. */
  val deliverToJs: Boolean,
  /** A frame to send back on the same socket (the Rust client core asking the host for an item again), or null. */
  val reply: String? = null,
) {
  companion object {
    @JvmField val PASSTHROUGH = NativeFrameDecision(deliverToJs = true)
  }
}

/**
 * A native consumer of one socket's inbound frames (the Rust client core in modules/goat-pen-rs). The socket's reader
 * thread calls [ingest] once per frame, in frame order, before the frame is queued for JavaScript, so it must return
 * quickly and never wait for the main or JS thread. A sink that cannot decide returns [NativeFrameDecision.PASSTHROUGH]:
 * the frame still reaches JavaScript.
 */
interface NativeFrameSink {
  fun ingest(socketId: String, text: String): NativeFrameDecision

  /**
   * The sink is released: the socket closed (called on its reader thread after its last frame was ingested and every
   * frame held for JavaScript was flushed), or a reply it asked for could not be sent (called on the socket's send
   * executor; later frames go to JavaScript). The sink is already unregistered.
   */
  fun socketClosed(socketId: String)
}

/**
 * Socket id -> its sink, read by GoatPenModule's reader threads. Empty unless the Rust client core is on: a socket
 * without a sink delivers every frame to JavaScript exactly as before. iOS twin: ios/NativeFrameIngress.swift.
 */
class NativeFrameIngress {
  private val sinks = ConcurrentHashMap<String, NativeFrameSink>()

  /** Hands [socketId]'s frames to [sink] from its next frame on. False when another sink holds the socket. */
  fun register(socketId: String, sink: NativeFrameSink): Boolean {
    val held = sinks.putIfAbsent(socketId, sink)
    return held == null || held === sink
  }

  /** Stops handing [socketId]'s frames to its sink; false when none was registered. */
  fun unregister(socketId: String): Boolean = sinks.remove(socketId) != null

  /** Sockets with a sink. */
  val count: Int get() = sinks.size

  /** The reader thread's call for one frame: the socket's sink decides; without one the frame goes to JavaScript. */
  fun route(socketId: String, text: String): NativeFrameDecision =
    sinks[socketId]?.ingest(socketId, text) ?: NativeFrameDecision.PASSTHROUGH

  /**
   * The reader thread's call after the socket's last frame, or the send executor's after a failed reply: forgets the
   * socket's sink, then tells it (once).
   */
  fun closed(socketId: String) {
    sinks.remove(socketId)?.socketClosed(socketId)
  }

  companion object {
    @JvmStatic val shared = NativeFrameIngress()
  }
}

