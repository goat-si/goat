package expo.modules.goatpenrs

import expo.modules.goatpenrs.core.ActivityListener
import expo.modules.goatpenrs.core.ChangeBatch
import expo.modules.goatpenrs.core.ChangeListener
import expo.modules.goatpenrs.core.ChangeSignal
import expo.modules.goatpenrs.core.ClientCoreEngine
import expo.modules.goatpenrs.core.ListenerException
import expo.modules.goatpenrs.core.TransportActivity
import java.util.concurrent.ExecutorService
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.ThreadFactory
import java.util.concurrent.atomic.AtomicReference

private class BridgeThreadFactory(private val thread: AtomicReference<Thread?>) : ThreadFactory {
  override fun newThread(runnable: Runnable): Thread = Thread(runnable, "goat-client-core").apply {
    isDaemon = true
    thread.set(this)
  }
}

/**
 * What the engine holds for a bridge: forwards through a weak reference, so the engine never keeps the bridge alive.
 * The first call that finds the bridge collected (its owner dropped it without close()) unsubscribes this listener:
 * a change listener left subscribed would keep the engine taking raw frames that nobody drains. The engine is held
 * weakly too, so the listener (held by the engine) forms no cycle with it. Listener calls run with no engine lock
 * held, so unsubscribing from inside one is allowed.
 */
private class WeakBridgeListener(
  private val target: WeakForwarder<GoatClientCoreBridge>,
  engine: ClientCoreEngine,
) : ChangeListener, ActivityListener {
  private val engine = java.lang.ref.WeakReference(engine)
  @Volatile var id: ULong? = null

  private fun released(): Nothing {
    id?.let { subscription -> runCatching { engine.get()?.unsubscribe(subscription) } }
    id = null
    throw ListenerException.Failed("bridge collected")
  }

  override fun onChangesAvailable(signal: ChangeSignal) {
    if (!target.invoke { it.onChangesAvailable(signal) }) released()
  }

  override fun onTransportActivity(activity: TransportActivity) {
    if (!target.invoke { it.onTransportActivity(activity) }) released()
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
  // One worker at a time (FIFO, so drains and heartbeats keep their order) that exits after 30 s idle: a bridge its
  // owner dropped without close() leaves no thread behind once the engine no longer reaches it.
  private val worker: ExecutorService =
    ThreadPoolExecutor(0, 1, 30, TimeUnit.SECONDS, LinkedBlockingQueue(), BridgeThreadFactory(workerThread))
  // start() holds it across engine.subscribe and close() takes it for the ids, so a close() racing start() sees them.
  private val lock = Any()
  @Volatile private var closed = false
  private var changeId: ULong? = null
  private var activityId: ULong? = null
  private val forwarder = WeakForwarder(this)
  private val changeListener = WeakBridgeListener(forwarder, engine)
  private val activityListener = WeakBridgeListener(forwarder, engine)

  /** Subscribe for the heartbeat and, with onBatch, as the engine's change listener (pending changes drain at once). */
  fun start() {
    synchronized(lock) {
      if (closed || activityId != null) return
      try {
        activityId = engine.subscribeActivity(activityListener).also { activityListener.id = it }
        if (onBatch == null) return
        changeId = engine.subscribe(changeListener).also { changeListener.id = it }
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
