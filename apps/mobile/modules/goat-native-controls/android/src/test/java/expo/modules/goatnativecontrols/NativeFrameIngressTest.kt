package expo.modules.goatnativecontrols

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class NativeFrameIngressTest {
  private class Sink(private val decide: (String) -> NativeFrameDecision) : NativeFrameSink {
    val seen = ArrayList<String>()
    val closed = ArrayList<String>()
    override fun ingest(socketId: String, text: String): NativeFrameDecision {
      seen.add("$socketId:$text")
      return decide(text)
    }
    override fun socketClosed(socketId: String) {
      closed.add(socketId)
    }
  }

  @Test
  fun aSocketWithoutASinkDeliversEveryFrame() {
    val ingress = NativeFrameIngress()
    assertEquals(NativeFrameDecision.PASSTHROUGH, ingress.route("s", "frame"))
    ingress.closed("s")
    assertEquals(0, ingress.count)
  }

  @Test
  fun eachSocketAsksOnlyItsOwnSink() {
    val ingress = NativeFrameIngress()
    val a = Sink { NativeFrameDecision(deliverToJs = false, reply = "resync") }
    val b = Sink { NativeFrameDecision.PASSTHROUGH }
    assertFalse("a socket that never opened takes no sink", ingress.register("a", a))
    ingress.opened("a")
    ingress.opened("b")
    assertTrue(ingress.register("a", a))
    assertTrue(ingress.register("b", b))
    assertTrue(ingress.register("a", a))
    assertFalse(ingress.register("a", b))
    assertEquals(NativeFrameDecision(deliverToJs = false, reply = "resync"), ingress.route("a", "1"))
    assertEquals(NativeFrameDecision.PASSTHROUGH, ingress.route("b", "2"))
    assertEquals(NativeFrameDecision.PASSTHROUGH, ingress.route("c", "3"))
    assertEquals(listOf("a:1"), a.seen)
    assertEquals(listOf("b:2"), b.seen)
  }

  @Test
  fun closeForgetsTheSinkThenTellsItOnce() {
    val ingress = NativeFrameIngress()
    val sink = Sink { NativeFrameDecision(deliverToJs = false) }
    ingress.opened("s")
    ingress.register("s", sink)
    ingress.closed("s")
    ingress.closed("s")
    assertEquals(listOf("s"), sink.closed)
    assertEquals(NativeFrameDecision.PASSTHROUGH, ingress.route("s", "after"))
    assertTrue(sink.seen.isEmpty())
    assertFalse("a closed socket takes no sink", ingress.register("s", sink))
    ingress.opened("s")
    assertTrue(ingress.register("s", sink))
    assertTrue(ingress.unregister("s"))
    assertFalse(ingress.unregister("s"))
    assertEquals(0, ingress.count)
  }
}

