package expo.modules.goatnativecontrols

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
 * Socket id -> its sink, read by the Pen socket reader threads (goat-pen-rs). Empty unless the Rust client core is
 * on: a socket without a sink delivers every frame to JavaScript exactly as before. iOS twin: ios/NativeFrameIngress.swift.
 */
class NativeFrameIngress {
  private val lock = Any()
  private val sinks = HashMap<String, NativeFrameSink>()
  /** Sockets between [opened] and [closed]: only these take a sink, so a sink never waits on a socket that is gone. */
  private val open = HashSet<String>()

  /** The socket owner's call when a socket opened, before its reader starts. */
  fun opened(socketId: String) {
    synchronized(lock) { open.add(socketId) }
  }

  /**
   * Hands [socketId]'s frames to [sink] from its next frame on. False when the socket is not open (never opened, already
   * closed, or released after a failed reply) or another sink holds it.
   */
  fun register(socketId: String, sink: NativeFrameSink): Boolean = synchronized(lock) {
    if (!open.contains(socketId)) return@synchronized false
    val held = sinks[socketId]
    if (held != null) return@synchronized held === sink
    sinks[socketId] = sink
    true
  }

  /** Stops handing [socketId]'s frames to its sink; false when none was registered. */
  fun unregister(socketId: String): Boolean = synchronized(lock) { sinks.remove(socketId) != null }

  /** Sockets with a sink. */
  val count: Int get() = synchronized(lock) { sinks.size }

  /** The reader thread's call for one frame: the socket's sink decides; without one the frame goes to JavaScript. */
  fun route(socketId: String, text: String): NativeFrameDecision {
    // Copied out of the lock: the sink runs with no lock held.
    val sink = synchronized(lock) { sinks[socketId] } ?: return NativeFrameDecision.PASSTHROUGH
    return sink.ingest(socketId, text)
  }

  /**
   * The reader thread's call after the socket's last frame, or the send executor's after a failed reply: forgets the
   * socket and its sink, then tells the sink (once).
   */
  fun closed(socketId: String) {
    val sink = synchronized(lock) {
      open.remove(socketId)
      sinks.remove(socketId)
    }
    sink?.socketClosed(socketId)
  }

  companion object {
    @JvmStatic val shared = NativeFrameIngress()
  }
}

