package expo.modules.goatpen

import java.util.Collections
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

/** Process-local build data only. Never store a node's advertised relays or a network decision. */
internal class PenRelayStartup(private val load: () -> String) {
  private val scheduled = AtomicBoolean()
  private val snapshot = AtomicReference<List<String>?>()

  fun schedule(submit: (() -> Unit) -> Unit) {
    if (scheduled.compareAndSet(false, true)) submit { read() }
  }

  /** Synchronous Expo function. Never wait for a worker or call Go on the JS thread. */
  fun peek(): List<String>? = snapshot.get()

  /** Workers only. Demand may overtake the launch worker without waiting for its result. */
  fun read(): List<String> {
    peek()?.let { return it }
    val raw = try {
      load()
    } catch (error: LinkageError) {
      // offModuleQueue rejects Exceptions. A missing JNI binding must also reject on demand.
      throw IllegalStateException("Pen relay list unavailable", error)
    }
    val list = Collections.unmodifiableList(raw.split('\n').filter { it.isNotEmpty() })
    if (list.isNotEmpty()) snapshot.compareAndSet(null, list)
    return list
  }
}
