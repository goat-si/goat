package expo.modules.goatpenrs.core

import android.os.SystemClock
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit

/**
 * Synchronous native inbound frame pipeline for Rust Pen sockets on Android:
 * 1. Suppresses unchanged `fleet_delta` heartbeat chatter and filters partial multi-machine deltas
 *    in Rust ([FleetProjectorHandle], scoped per `(socketId, generation)`).
 * 2. Coalesces inbound JS-bound text frames in Rust ([FrameBatcherHandle], idle-first 0 ms fast path,
 *    48 ms / 64 frames / 256 KiB burst window, immediate FIFO barrier flush, adjacent same-item
 *    `text_append` / `terminal_output` folded into one frame) and emits batched
 *    `"onPenSocketMessages"` events. With an active scope ([setActiveScope]), other threads and
 *    background sockets wait 250 ms and keep only their latest status snapshots.
 *
 * iOS twin: `ios/GoatPenFramePipeline.swift`.
 */
class GoatPenFramePipeline(
  config: FfiBatcherConfig = defaultFrameBatcherConfig(),
  private val nowMs: () -> ULong = { SystemClock.elapsedRealtime().coerceAtLeast(0L).toULong() },
  private val emitBatch: (socketId: String, generation: ULong, frames: List<String>) -> Unit,
) {
  private val maxProjectors = 64
  private val lock = Any()
  private val batcher = FrameBatcherHandle(config)
  private val fleetProjectors = LinkedHashMap<String, FleetProjectorHandle>()
  private var scheduler: ScheduledExecutorService? = null
  private var pendingFlush: ScheduledFuture<*>? = null
  private var scheduledDeadlineMs: ULong? = null
  private var timerToken: Long = 0L
  private var fleetFramesSuppressed: Long = 0L
  private var destroyed = false

  fun enqueueText(socketId: String, generation: ULong, text: String) {
    synchronized(lock) {
      if (destroyed) return
      val mayBeFleet =
        text.contains("\"fleet_delta\"") ||
        text.contains("\"fleet_summary\"") ||
        text.contains("\\u")
      val outbound = if (mayBeFleet) {
        val projector = projectorLocked(projectorKey(socketId, generation))
        val outcome = projector.applyFrameJson(text)
        if (outcome.handled && outcome.suppressed) {
          fleetFramesSuppressed += 1L
          return
        }
        outcome.filteredJson ?: text
      } else {
        text
      }
      val now = nowMs()
      val batches = batcher.pushFrame(socketId, generation, outbound, now)
      syncTimerLocked(now)
      for (batch in batches) {
        if (batch.frames.isNotEmpty()) {
          emitBatch(batch.socketId, batch.generation, batch.frames)
        }
      }
    }
  }

  /** Flushes buffered text for `(socketId, generation)` before binary delivery to preserve order. */
  fun flushSocket(socketId: String, generation: ULong) {
    synchronized(lock) {
      if (destroyed) return
      val batch = batcher.flushSocket(socketId, generation)
      if (batch != null && batch.frames.isNotEmpty()) {
        emitBatch(batch.socketId, batch.generation, batch.frames)
      }
      syncTimerLocked(nowMs())
    }
  }

  fun finishSocket(socketId: String, generation: ULong, onClosed: () -> Unit) {
    synchronized(lock) {
      fleetProjectors.remove(projectorKey(socketId, generation))?.close()
      if (!destroyed) {
        val tail = batcher.finishSocket(socketId, generation)
        if (tail != null && tail.frames.isNotEmpty()) {
          emitBatch(tail.socketId, tail.generation, tail.frames)
        }
        syncTimerLocked(nowMs())
      }
      // When already destroyed, never touch closed UniFFI handles; still deliver terminal close.
      onClosed()
    }
  }

  /**
   * Marks what the person is looking at: frames of [threadId], and frames without a thread on
   * [socketIds], keep the active window. Queued frames that come into view are emitted at once.
   */
  fun setActiveScope(socketIds: List<String>, threadId: String?) {
    synchronized(lock) {
      if (destroyed) return
      val now = nowMs()
      val shown = batcher.setActiveScope(socketIds, threadId, now)
      syncTimerLocked(now)
      for (batch in shown) {
        if (batch.frames.isNotEmpty()) {
          emitBatch(batch.socketId, batch.generation, batch.frames)
        }
      }
    }
  }

  /** Nothing is focused: every socket returns to the active window. */
  fun clearActiveScope() {
    synchronized(lock) {
      if (destroyed) return
      val now = nowMs()
      val due = batcher.clearActiveScope(now)
      syncTimerLocked(now)
      for (batch in due) {
        if (batch.frames.isNotEmpty()) {
          emitBatch(batch.socketId, batch.generation, batch.frames)
        }
      }
    }
  }

  fun flushAllNow() {
    synchronized(lock) {
      cancelTimerLocked()
      if (destroyed) return
      val batches = batcher.flushAll()
      for (batch in batches) {
        if (batch.frames.isNotEmpty()) {
          emitBatch(batch.socketId, batch.generation, batch.frames)
        }
      }
    }
  }

  fun stats(): Map<String, Double> = synchronized(lock) {
    if (destroyed) {
      return mapOf(
        "framesIn" to 0.0,
        "batchesOut" to 0.0,
        "barrierFlushes" to 0.0,
        "sizeFlushes" to 0.0,
        "windowFlushes" to 0.0,
        "mergedFrames" to 0.0,
        "supersededFrames" to 0.0,
        "scopeFlushes" to 0.0,
        "fleetFramesSuppressed" to fleetFramesSuppressed.toDouble(),
      )
    }
    val s = batcher.stats()
    mapOf(
      "framesIn" to s.framesIn.toDouble(),
      "batchesOut" to s.batchesOut.toDouble(),
      "barrierFlushes" to s.barrierFlushes.toDouble(),
      "sizeFlushes" to s.sizeFlushes.toDouble(),
      "windowFlushes" to s.windowFlushes.toDouble(),
      "mergedFrames" to s.mergedFrames.toDouble(),
      "supersededFrames" to s.supersededFrames.toDouble(),
      "scopeFlushes" to s.scopeFlushes.toDouble(),
      "fleetFramesSuppressed" to fleetFramesSuppressed.toDouble(),
    )
  }

  fun destroy() {
    val execToStop: ScheduledExecutorService?
    synchronized(lock) {
      destroyed = true
      cancelTimerLocked()
      execToStop = scheduler.also { scheduler = null }
      for (projector in fleetProjectors.values) {
        projector.close()
      }
      fleetProjectors.clear()
      batcher.flushAll()
      batcher.close()
    }
    execToStop?.shutdownNow()
  }

  private fun projectorKey(socketId: String, generation: ULong): String = "$socketId#$generation"

  private fun projectorLocked(key: String): FleetProjectorHandle {
    fleetProjectors[key]?.let { return it }
    while (fleetProjectors.size >= maxProjectors) {
      val oldest = fleetProjectors.entries.iterator().next()
      fleetProjectors.remove(oldest.key)
      oldest.value.close()
    }
    return FleetProjectorHandle().also { fleetProjectors[key] = it }
  }

  private fun cancelTimerLocked() {
    timerToken += 1L
    pendingFlush?.cancel(false)
    pendingFlush = null
    scheduledDeadlineMs = null
  }

  private fun ensureSchedulerLocked(): ScheduledExecutorService =
    scheduler ?: Executors.newSingleThreadScheduledExecutor { runnable ->
      Thread(runnable, "goat-pen-rs-batcher").apply { isDaemon = true }
    }.also { scheduler = it }

  private fun syncTimerLocked(now: ULong) {
    if (destroyed) {
      cancelTimerLocked()
      return
    }
    val deadline = batcher.nextDeadlineMs()
    if (deadline == null) {
      cancelTimerLocked()
      return
    }
    if (scheduledDeadlineMs == deadline && pendingFlush != null) {
      return
    }
    cancelTimerLocked()
    scheduledDeadlineMs = deadline
    val token = timerToken
    val delayMs = if (deadline > now) (deadline - now).toLong().coerceAtLeast(1L) else 1L
    pendingFlush = ensureSchedulerLocked().schedule(
      { onTimerFired(token) },
      delayMs,
      TimeUnit.MILLISECONDS,
    )
  }

  private fun onTimerFired(token: Long) {
    synchronized(lock) {
      if (destroyed || token != timerToken) return
      pendingFlush = null
      scheduledDeadlineMs = null
      val now = nowMs()
      val due = batcher.flushDue(now)
      for (batch in due) {
        if (batch.frames.isNotEmpty()) {
          emitBatch(batch.socketId, batch.generation, batch.frames)
        }
      }
      syncTimerLocked(now)
    }
  }
}
