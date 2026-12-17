package expo.modules.goatpen

import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.Future
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class PenRelayStartupTest {
  /** A build that links goat-pen-rs (manifest si.goat.pen.rs_linked) makes no Go call at launch (mobile Pen L1-E). */
  @Test fun preloadsGoRelaysOnlyWithoutTheRustLibrary() {
    assertTrue(shouldPreloadGoRelays(null))
    assertTrue(shouldPreloadGoRelays("false"))
    assertTrue(!shouldPreloadGoRelays("true"))
  }

  @Test fun activityRecreationDoesNotRescheduleOrMutateTheChannelList() {
    var reads = 0
    val startup = PenRelayStartup { reads++; "second\n\nfirst\n" }
    var work: (() -> Unit)? = null
    startup.schedule { work = it }
    assertNull(startup.peek())
    assertEquals(0, reads)
    work!!()
    startup.schedule { error("activity recreation scheduled a second load") }
    assertEquals(listOf("second", "first"), startup.peek())
    assertThrows(UnsupportedOperationException::class.java) {
      (startup.peek() as MutableList<String>).clear()
    }
    assertEquals(listOf("second", "first"), startup.read())
    assertEquals(1, reads)
  }

  @Test fun demandNeverJoinsASlowLaunchWorker() {
    val entered = CountDownLatch(1)
    val release = CountDownLatch(1)
    val reads = AtomicInteger()
    val startup = PenRelayStartup {
      if (reads.incrementAndGet() == 1) {
        entered.countDown()
        check(release.await(10, TimeUnit.SECONDS))
      }
      "relay"
    }
    val executor = Executors.newSingleThreadExecutor()
    try {
      lateinit var loading: Future<*>
      startup.schedule { work -> loading = executor.submit { work() } }
      assertTrue(entered.await(5, TimeUnit.SECONDS))
      assertNull(startup.peek())
      assertEquals(listOf("relay"), startup.read())
      assertEquals(listOf("relay"), startup.peek())
      release.countDown()
      loading.get(5, TimeUnit.SECONDS)
    } finally {
      release.countDown()
      executor.shutdown()
      assertTrue(executor.awaitTermination(5, TimeUnit.SECONDS))
    }
    assertEquals(2, reads.get())
  }

  @Test fun linkageIsAnExceptionOnBothPathsAndEmptyResultsStayUncached() {
    var attempts = 0
    val startup = PenRelayStartup {
      when (++attempts) {
        1 -> throw UnsatisfiedLinkError()
        2 -> throw NoClassDefFoundError()
        3 -> ""
        else -> "relay"
      }
    }
    startup.schedule { work -> assertThrows(IllegalStateException::class.java) { work() } }
    assertNull(startup.peek())
    assertThrows(IllegalStateException::class.java) { startup.read() }
    assertEquals(emptyList<String>(), startup.read())
    assertNull(startup.peek())
    assertEquals(listOf("relay"), startup.read())
    assertEquals(listOf("relay"), startup.peek())
  }
}
