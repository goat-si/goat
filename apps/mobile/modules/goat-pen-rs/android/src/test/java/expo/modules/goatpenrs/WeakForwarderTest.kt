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
    repeat(100) {
      if (weak.get() == null) return@repeat
      System.gc()
      Thread.sleep(10)
    }
    assertNull(weak.get())
    assertFalse(forwarder.invoke { it.calls++ })
  }
}
