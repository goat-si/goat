package expo.modules.goatpen

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.net.InetAddress

class InboundBatcherTest {
  private class Manual {
    var now = 1_000_000_000L
    val timers = ArrayList<Pair<Long, () -> Unit>>()
    val cancelled = HashSet<Int>()
    val delivered = ArrayList<Pair<String, List<String>>>()
    val batcher = InboundBatcher<String, String>(
      now = { now },
      schedule = { delay, work ->
        timers.add(delay to work)
        val i = timers.size - 1
        val cancel: () -> Unit = { cancelled.add(i) }
        cancel
      },
      deliver = { key, frames -> delivered.add(key to frames) },
    )
    fun pending(): List<Long> = timers.withIndex().filter { it.index !in cancelled }.map { it.value.first }
    fun fire() {
      val due = timers.withIndex().filter { it.index !in cancelled }
      timers.indices.forEach { cancelled.add(it) }
      due.forEach { it.value.second() }
    }
    val flat get() = delivered.flatMap { it.second }
  }

  @Test fun defaults() {
    val b = Manual().batcher
    assertEquals(2_000_000L, b.windowNs)
    assertEquals(64, b.maxFrames)
    assertEquals(256 * 1024, b.maxBytes)
  }

  @Test fun idleFrameGoesAtOnce() {
    val m = Manual()
    m.batcher.enqueue("s", "a", 1)
    assertEquals(listOf("a"), m.flat)
    assertTrue(m.pending().isEmpty())
    m.now += 2_000_000
    m.batcher.enqueue("s", "b", 1)
    assertEquals(listOf(listOf("a"), listOf("b")), m.delivered.map { it.second })
  }

  @Test fun burstWaitsTheWindowAndKeepsOrder() {
    val m = Manual()
    m.batcher.enqueue("s", "a", 1)
    m.now += 500_000
    m.batcher.enqueue("s", "b", 1)
    m.now += 500_000
    m.batcher.enqueue("s", "c", 1)
    assertEquals(1, m.delivered.size)
    assertEquals(listOf(2_000_000L), m.pending())
    m.fire()
    assertEquals(listOf("b", "c"), m.delivered[1].second)
    m.now += 100_000
    m.batcher.enqueue("s", "d", 1)
    assertEquals(2, m.delivered.size)
    m.fire()
    assertEquals(listOf("a", "b", "c", "d"), m.flat)
  }

  @Test fun capsFlushAtOnceAndOrderHolds() {
    val m = Manual()
    m.batcher.enqueue("s", "first", 1)
    repeat(64) { m.batcher.enqueue("s", "f$it", 1) }
    assertEquals(64, m.delivered[1].second.size)
    assertTrue(m.pending().isEmpty())
    val n = Manual()
    n.batcher.enqueue("s", "first", 1)
    n.batcher.enqueue("s", "big1", 200 * 1024)
    assertEquals(1, n.delivered.size)
    n.batcher.enqueue("s", "big2", 56 * 1024)
    assertEquals(listOf("big1", "big2"), n.delivered[1].second)
    val o = Manual()
    val sent = (0 until 300).map { "x$it" }
    sent.forEach { o.batcher.enqueue("s", it, 10); o.now += 1_000 }
    o.fire()
    assertEquals(sent, o.flat)
    assertTrue(o.delivered.all { it.second.size <= 64 })
  }

  @Test fun finishDropReset() {
    val m = Manual()
    m.batcher.enqueue("s", "a", 1)
    m.batcher.enqueue("s", "b", 1)
    m.batcher.finish("s")
    assertEquals(listOf("a", "b"), m.flat)
    m.batcher.enqueue("s", "c", 1)
    m.batcher.enqueue("s", "d", 1)
    m.batcher.drop("s")
    m.batcher.enqueue("t", "e", 1)
    m.batcher.enqueue("t", "f", 1)
    m.batcher.reset()
    m.fire()
    assertEquals(listOf("a", "b", "c", "e"), m.flat)
  }

  @Test fun discoveryHelpers() {
    val node = "abcdefghijklmnopqrstuvwxyz"
    assertEquals(node, PenLanDiscovery.directNode(node, mapOf("node" to node, "caps" to "direct,relay")))
    assertNull(PenLanDiscovery.directNode(node, mapOf("node" to node, "caps" to "relay")))
    assertNull(PenLanDiscovery.directNode(node, mapOf("node" to "other", "caps" to "direct")))
    assertEquals("192.168.1.20:47021", PenLanDiscovery.hostPort(InetAddress.getByName("192.168.1.20"), 47021))
    assertEquals("[fd7a:115c:a1e0:0:0:0:0:1]:47022", PenLanDiscovery.hostPort(InetAddress.getByName("fd7a:115c:a1e0::1"), 47022))
    assertNull(PenLanDiscovery.hostPort(InetAddress.getByName("192.168.1.20"), 0))
    assertNull(PenLanDiscovery.hostPort(null, 1))
  }
}
