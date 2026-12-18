package expo.modules.goatpenrs

import expo.modules.goatpenrs.core.ActivityListener
import expo.modules.goatpenrs.core.ChangeBatch
import expo.modules.goatpenrs.core.ChangeListener
import expo.modules.goatpenrs.core.ChangeSignal
import expo.modules.goatpenrs.core.ClientCoreEngine
import expo.modules.goatpenrs.core.ListenerException
import expo.modules.goatpenrs.core.TransportActivity
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.TimeUnit
import java.util.concurrent.ThreadFactory
import java.util.concurrent.atomic.AtomicReference

private class BridgeThreadFactory(private val thread: AtomicReference<Thread?>) : ThreadFactory {
  override fun newThread(runnable: Runnable): Thread = Thread(runnable, "goat-client-core").apply {
    isDaemon = true
    thread.set(this)
  }
}

private class WeakChangeListener(private val target: WeakForwarder<GoatClientCoreBridge>) : ChangeListener {
  override fun onChangesAvailable(signal: ChangeSignal) {
    if (!target.invoke { it.onChangesAvailable(signal) }) throw ListenerException.Failed("bridge collected")
  }
}

private class WeakActivityListener(private val target: WeakForwarder<GoatClientCoreBridge>) : ActivityListener {
  override fun onTransportActivity(activity: TransportActivity) {
    if (!target.invoke { it.onTransportActivity(activity) }) throw ListenerException.Failed("bridge collected")
  }
}

/**
 * Connects a [ClientCoreEngine] (crates/goat2-client-ffi) to the app.
 *
 * The engine calls this bridge on whatever thread ingested the frames, with no Rust lock held, and the bridge never
 * blocks there: a wake schedules a drain on its own single thread (until hasMore is false, each batch to onBatch),
 * and each heartbeat is handed to onActivity on that thread (the JS side touches its silence watchdog and socket
 * governor lease with it). With onBatch null the bridge takes only the heartbeat and leaves the change queue to its
 * one drainer. Once closed it throws from every engine call, so a wake it can no longer serve is re-armed for the next
 * listener. The engine holds weak forwarding listeners; call [close] when done.
 */
class GoatClientCoreBridge(
  val engine: ClientCoreEngine,
  private val drainBudget: ULong = 64uL * 1024uL,
  private val onBatch: ((ChangeBatch) -> Unit)?,
  private val onActivity: (TransportActivity) -> Unit,
  private val onError: (Throwable) -> Unit,
) : ChangeListener, ActivityListener, AutoCloseable {
  private val workerThread = AtomicReference<Thread?>()
  private val worker: ExecutorService = Executors.newSingleThreadExecutor(BridgeThreadFactory(workerThread))
  // start() holds it across engine.subscribe and close() takes it for the ids, so a close() racing start() sees them.
  private val lock = Any()
  @Volatile private var closed = false
  private var changeId: ULong? = null
  private var activityId: ULong? = null
  private val forwarder = WeakForwarder(this)
  private val changeListener = WeakChangeListener(forwarder)
  private val activityListener = WeakActivityListener(forwarder)

  /** Subscribe for the heartbeat and, with onBatch, as the engine's change listener (pending changes drain at once). */
  fun start() {
    synchronized(lock) {
      if (closed || activityId != null) return
      try {
        activityId = engine.subscribeActivity(activityListener)
        if (onBatch == null) return
        changeId = engine.subscribe(changeListener)
      } catch (error: Throwable) {
        close()
        throw error
      }
    }
  }

  /**
   * Unsubscribe and stop the worker thread, waiting briefly for a drain in progress so the engine can be closed (not
   * when called from the worker itself, from onBatch or onError).
   */
  override fun close() {
    val ids = synchronized(lock) {
      closed = true
      listOfNotNull(changeId, activityId).also {
        changeId = null
        activityId = null
      }
    }
    for (id in ids) {
      try {
        engine.unsubscribe(id)
      } catch (error: Throwable) {
        onError(error)
      }
    }
    worker.shutdown()
    if (Thread.currentThread() !== workerThread.get()) worker.awaitTermination(2, TimeUnit.SECONDS)
  }

  /**
   * Flush, then close, on the worker: the heartbeat not yet signalled and every queued change reach their handlers first
   * (a socket that closed hands over what it read before its engine goes). The change listener is unsubscribed before the
   * last drain, so the engine takes no frame that drain would miss. Returns at once.
   */
  fun finish() {
    val flush = Runnable {
      if (!closed) {
        try {
          engine.takeTransportActivity()?.let(onActivity)
        } catch (error: Throwable) {
          onError(error)
        }
        val change = synchronized(lock) { changeId.also { changeId = null } }
        if (change != null) {
          try {
            engine.unsubscribe(change)
          } catch (error: Throwable) {
            onError(error)
          }
        }
        drain()
      }
      close()
    }
    try {
      worker.execute(flush)
    } catch (_: RejectedExecutionException) {
      close()
    }
  }

  override fun onChangesAvailable(signal: ChangeSignal) {
    schedule { drain() }
  }

  override fun onTransportActivity(activity: TransportActivity) {
    schedule { if (!closed) onActivity(activity) }
  }

  private fun schedule(task: () -> Unit) {
    if (closed) throw ListenerException.Failed("bridge closed")
    try {
      worker.execute(task)
    } catch (_: RejectedExecutionException) {
      throw ListenerException.Failed("bridge closed")
    }
  }

  private fun drain() {
    val consume = onBatch ?: return
    try {
      while (!closed) {
        val batch = engine.drainChanges(drainBudget)
        if (batch.changes.isNotEmpty()) consume(batch)
        if (!batch.hasMore) return
      }
    } catch (error: Throwable) {
      if (!closed) onError(error)
    }
  }
}
