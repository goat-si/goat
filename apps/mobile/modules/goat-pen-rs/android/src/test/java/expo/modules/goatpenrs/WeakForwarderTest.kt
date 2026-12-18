package expo.modules.goatpenrs

import java.lang.ref.WeakReference
import org.junit.Assert.*
import org.junit.Test

class WeakForwarderTest {
  private class Receiver { var calls = 0 }

  @Test fun forwardsAndDoesNotRetainReceiver() {
    var receiver: Receiver? = Receiver()
    val weak = WeakReference(receiver)
    val forwarder = WeakForwarder(requireNotNull(receiver))
    forwarder.invoke { it.calls++ }
    assertEquals(1, receiver!!.calls)
    receiver = null
    // Bounded GC poll (up to 10 s): a collection has no readiness signal to wait for.
    val deadline = System.nanoTime() + 10_000_000_000L
    while (weak.get() != null && System.nanoTime() < deadline) {
      System.gc()
      Thread.yield()
    }
    assertNull(weak.get())
    assertFalse(forwarder.invoke { it.calls++ })
  }
}
