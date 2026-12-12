package expo.modules.goatpenrs

import expo.modules.goatpenrs.core.ChangeBatch
import expo.modules.goatpenrs.core.ChangeListener
import expo.modules.goatpenrs.core.ChangeSignal
import expo.modules.goatpenrs.core.ClientCoreEngine
import expo.modules.goatpenrs.core.TransportActivity
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.atomic.AtomicReference

/**
 * Connects a [ClientCoreEngine] (crates/goat2-client-ffi) to the app's native feed.
 *
 * The engine calls [onChangesAvailable] and [onTransportActivity] on whatever thread ingested the frames, with no
 * Rust lock held. This bridge never blocks there: a wake only schedules a drain on its own single thread, which
 * drains until hasMore is false and hands each batch to onBatch; the heartbeat goes straight to onActivity (the JS
 * side touches its silence watchdog and socket governor lease with it). The engine holds this bridge strongly while
 * subscribed, so call [close] when the feed goes away.
 */
class GoatClientCoreBridge(
  val engine: ClientCoreEngine,
  private val drainBudget: ULong = 64uL * 1024uL,
  private val onBatch: (ChangeBatch) -> Unit,
  private val onActivity: (TransportActivity) -> Unit,
  private val onError: (Throwable) -> Unit,
) : ChangeListener, AutoCloseable {
  private val drainer: ExecutorService = Executors.newSingleThreadExecutor { runnable ->
    Thread(runnable, "goat-client-core-drain").apply { isDaemon = true }
  }
  private val subscription = AtomicReference<ULong?>(null)

  /** Subscribe to the engine. Pending changes are drained right away. */
  fun start() {
    val id = engine.subscribe(this)
    if (!subscription.compareAndSet(null, id)) engine.unsubscribe(id)
  }

  /** Unsubscribe and stop the drain thread. A wake already in flight can still drain once. */
  override fun close() {
    subscription.getAndSet(null)?.let { id ->
      try {
        engine.unsubscribe(id)
      } catch (error: Throwable) {
        onError(error)
      }
    }
    drainer.shutdown()
  }

  override fun onChangesAvailable(signal: ChangeSignal) {
    try {
      drainer.execute { drain() }
    } catch (_: RejectedExecutionException) {
      // Closed: nothing drains any more.
    }
  }

  override fun onTransportActivity(activity: TransportActivity) {
    onActivity(activity)
  }

  private fun drain() {
    try {
      while (true) {
        val batch = engine.drainChanges(drainBudget)
        if (batch.changes.isNotEmpty()) onBatch(batch)
        if (!batch.hasMore) return
      }
    } catch (error: Throwable) {
      onError(error)
    }
  }
}
