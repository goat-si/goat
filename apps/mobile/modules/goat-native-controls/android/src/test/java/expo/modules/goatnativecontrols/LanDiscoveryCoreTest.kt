package expo.modules.goatnativecontrols

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LanDiscoveryCoreTest {
  private data class Service(val name: String)

  private class Timer(val atMs: Long, val work: () -> Unit, var cancelled: Boolean = false)

  private class FakePlatform : LanDiscoveryCore.Platform<Service> {
    var nowMs = 0L
    val timers = mutableListOf<Timer>()
    var used = false
    var browses = mutableListOf<Long>()
    var stops = 0
    var cancellable = true
    val resolves = mutableListOf<Pair<Service, Long>>()
    val cancelledResolves = mutableListOf<Long>()
    override fun schedule(delayMs: Long, work: () -> Unit): () -> Unit {
      val timer = Timer(nowMs + delayMs, work)
      timers.add(timer)
      return { timer.cancelled = true }
    }
    override fun usedBefore() = used
    override fun markUsed() { used = true }
    override fun startBrowse(browseId: Long): Boolean { browses.add(browseId); return true }
    override fun stopBrowse() { stops += 1 }
    override fun resolve(service: Service, token: Long): () -> Unit {
      resolves.add(service to token)
      return { cancelledResolves.add(token) }
    }
    override fun serviceName(service: Service) = service.name
    override val canCancelResolve get() = cancellable

    fun advance(ms: Long) {
      val until = nowMs + ms
      while (true) {
        val next = timers.filter { !it.cancelled && it.atMs <= until }.minByOrNull { it.atMs } ?: break
        timers.remove(next)
        nowMs = next.atMs
        next.work()
      }
      nowMs = until
    }
  }

  private fun core(platform: FakePlatform, events: MutableList<String> = mutableListOf()) =
    LanDiscoveryCore(platform) { events.add(it) }

  @Test fun browsesInBoundedWindowsAndPausesInTheBackground() {
    val platform = FakePlatform()
    val discovery = core(platform)
    discovery.start()
    assertEquals(1, platform.browses.size)
    assertTrue(platform.used)
    assertEquals(true, discovery.status("n").getValue("browsing"))
    platform.advance(LanDiscoveryCore.BROWSE_WINDOW_MS - 1)
    // A dial during the window extends it instead of starting a second browse.
    discovery.start()
    platform.advance(LanDiscoveryCore.BROWSE_WINDOW_MS - 1)
    assertEquals(1, platform.browses.size)
    assertEquals(0, platform.stops)
    platform.advance(1)
    assertEquals(1, platform.stops)
    assertEquals(false, discovery.status("n").getValue("browsing"))

    discovery.start()
    discovery.pause()
    assertEquals(2, platform.stops)
    // Paused: a network change does not open a window; only start() (a dial, the foreground) does.
    discovery.networkChanged("wifi")
    discovery.networkChanged("cellular")
    assertEquals(2, platform.browses.size)
    discovery.start()
    assertEquals(3, platform.browses.size)
  }

  @Test fun startIfUsedBeforeOnlyBrowsesAfterAnEarlierBrowse() {
    val platform = FakePlatform()
    val discovery = core(platform)
    discovery.startIfUsedBefore()
    assertEquals(0, platform.browses.size)
    platform.used = true
    discovery.startIfUsedBefore()
    assertEquals(1, platform.browses.size)
  }

  @Test fun resolvesOneAtATimeAndEmitsADebouncedCandidate() {
    val platform = FakePlatform()
    val events = mutableListOf<String>()
    val discovery = core(platform, events)
    discovery.start()
    val browse = platform.browses.last()
    discovery.browseStarted(browse)
    discovery.serviceFound(browse, Service("node-a"))
    discovery.serviceFound(browse, Service("node-b"))
    assertEquals(listOf("node-a"), platform.resolves.map { it.first.name })
    discovery.resolved(platform.resolves[0].second, LanDiscoveryCore.Resolution("node-a", "192.168.1.20:7000"))
    assertEquals(listOf("node-a", "node-b"), platform.resolves.map { it.first.name })
    assertEquals("192.168.1.20:7000", discovery.candidates("node-a"))
    assertEquals(
      mapOf("permission" to "granted", "browsing" to true, "advertised" to true, "resolved" to true, "lastResult" to "resolved"),
      discovery.status("node-a"),
    )
    assertEquals(listOf<String>(), events)
    platform.advance(LanDiscoveryCore.CANDIDATE_DEBOUNCE_MS)
    assertEquals(listOf("node-a"), events)
    // The same address again is not news.
    discovery.serviceFound(browse, Service("node-a"))
    discovery.resolved(platform.resolves[1].second, LanDiscoveryCore.Resolution(null, null))
    discovery.resolved(platform.resolves[2].second, LanDiscoveryCore.Resolution("node-a", "192.168.1.20:7000"))
    platform.advance(LanDiscoveryCore.CANDIDATE_DEBOUNCE_MS)
    assertEquals(listOf("node-a"), events)
  }

  @Test fun aStuckResolveTimesOutAndALateAnswerIsIgnored() {
    val platform = FakePlatform()
    val discovery = core(platform)
    discovery.start()
    val browse = platform.browses.last()
    discovery.serviceFound(browse, Service("node-a"))
    discovery.serviceFound(browse, Service("node-b"))
    val stuck = platform.resolves[0].second
    platform.advance(LanDiscoveryCore.RESOLVE_TIMEOUT_MS)
    assertEquals(listOf(stuck), platform.cancelledResolves)
    assertEquals("timeout", discovery.status("node-a").getValue("lastResult"))
    assertEquals(listOf("node-a", "node-b"), platform.resolves.map { it.first.name })
    discovery.resolved(stuck, LanDiscoveryCore.Resolution("node-a", "192.168.1.20:7000"))
    assertEquals("", discovery.candidates("node-a"))
    // A failure moves the queue on too.
    discovery.resolveFailed(platform.resolves[1].second)
    assertEquals("timeout", discovery.status("node-b").getValue("lastResult"))
  }

  @Test fun anUnusableAddressIsReportedAndALostServiceIsForgotten() {
    val platform = FakePlatform()
    val discovery = core(platform)
    discovery.start()
    val browse = platform.browses.last()
    discovery.serviceFound(browse, Service("node-a"))
    discovery.resolved(platform.resolves[0].second, LanDiscoveryCore.Resolution("node-a", null))
    assertEquals("unusable", discovery.status("node-a").getValue("lastResult"))
    discovery.serviceFound(browse, Service("node-a"))
    discovery.resolved(platform.resolves[1].second, LanDiscoveryCore.Resolution("node-a", "10.0.0.2:7000"))
    discovery.serviceLost(browse, "node-a")
    assertEquals("", discovery.candidates("node-a"))
    assertEquals(false, discovery.status("node-a").getValue("advertised"))
  }

  @Test fun aNetworkChangeDropsTheOldNetworksAddressesAndBrowsesTheNewOne() {
    val platform = FakePlatform()
    val discovery = core(platform)
    discovery.networkChanged("wifi a")
    assertEquals(0, platform.browses.size)
    discovery.start()
    val browse = platform.browses.last()
    discovery.serviceFound(browse, Service("node-a"))
    discovery.resolved(platform.resolves[0].second, LanDiscoveryCore.Resolution("node-a", "192.168.1.20:7000"))
    discovery.networkChanged("wifi a")
    assertEquals("192.168.1.20:7000", discovery.candidates("node-a"))
    discovery.networkChanged("wifi b")
    assertEquals("", discovery.candidates("node-a"))
    assertEquals("", discovery.status("node-a").getValue("lastResult"))
    assertEquals(2, platform.browses.size)
    // Results of the old browse arrive late and are ignored.
    discovery.serviceFound(browse, Service("node-c"))
    assertEquals(1, platform.resolves.size)
  }

  @Test fun pauseEndsResolutionsInFlightButKeepsAddresses() {
    val platform = FakePlatform()
    val events = mutableListOf<String>()
    val discovery = core(platform, events)
    discovery.start()
    val browse = platform.browses.last()
    discovery.serviceFound(browse, Service("node-a"))
    discovery.resolved(platform.resolves[0].second, LanDiscoveryCore.Resolution("node-a", "192.168.1.20:7000"))
    discovery.serviceFound(browse, Service("node-b"))
    discovery.pause()
    assertEquals(listOf(platform.resolves[1].second), platform.cancelledResolves)
    assertEquals("192.168.1.20:7000", discovery.candidates("node-a"))
    platform.advance(LanDiscoveryCore.CANDIDATE_DEBOUNCE_MS)
    assertEquals(listOf("node-a"), events)
  }

  @Test fun stopEndsEverythingForGood() {
    val platform = FakePlatform()
    val events = mutableListOf<String>()
    val discovery = core(platform, events)
    discovery.start()
    val browse = platform.browses.last()
    discovery.serviceFound(browse, Service("node-a"))
    discovery.resolved(platform.resolves[0].second, LanDiscoveryCore.Resolution("node-a", "192.168.1.20:7000"))
    discovery.stop()
    platform.advance(LanDiscoveryCore.CANDIDATE_DEBOUNCE_MS)
    assertEquals(listOf<String>(), events)
    discovery.start()
    assertEquals(1, platform.browses.size)
    assertFalse(discovery.status("node-a").getValue("resolved") as Boolean)
  }

  @Test fun aBrowseThatFailsToStartCanBeStartedAgain() {
    val platform = FakePlatform()
    val discovery = core(platform)
    discovery.start()
    discovery.browseFailed(platform.browses.last())
    assertEquals(false, discovery.status("n").getValue("browsing"))
    assertEquals("unknown", discovery.status("n").getValue("permission"))
    discovery.start()
    assertEquals(2, platform.browses.size)
  }
  @Test fun theBackgroundWinsOverAStartupThatLandsAfterIt() {
    val platform = FakePlatform()
    platform.used = true
    val discovery = core(platform)
    // Host pause reaches the discovery thread before slow module startup asks to browse.
    discovery.pause()
    discovery.startIfUsedBefore()
    assertEquals(0, platform.browses.size)
    discovery.networkChanged("wifi a")
    discovery.networkChanged("wifi b")
    assertEquals(0, platform.browses.size)
    discovery.resume()
    assertEquals(1, platform.browses.size)
  }

  @Test fun aResolveAndroidCannotCancelKeepsTheResolverBusyUntilItAnswers() {
    val platform = FakePlatform()
    platform.cancellable = false
    val discovery = core(platform)
    discovery.start()
    val browse = platform.browses.last()
    discovery.serviceFound(browse, Service("node-a"))
    discovery.serviceFound(browse, Service("node-b"))
    platform.advance(LanDiscoveryCore.RESOLVE_TIMEOUT_MS)
    assertEquals("timeout", discovery.status("node-a").getValue("lastResult"))
    // The platform still runs the first resolve: a second would fail while it is outstanding.
    assertEquals(1, platform.resolves.size)
    discovery.resolved(platform.resolves[0].second, LanDiscoveryCore.Resolution("node-a", "192.168.1.20:7000"))
    assertEquals(listOf("node-a", "node-b"), platform.resolves.map { it.first.name })
    assertEquals("", discovery.candidates("node-a"))
  }

  @Test fun aResolveThatNeverAnswersReleasesTheResolverAfterTheHardCap() {
    val platform = FakePlatform()
    platform.cancellable = false
    val discovery = core(platform)
    discovery.start()
    discovery.serviceFound(platform.browses.last(), Service("node-a"))
    platform.advance(LanDiscoveryCore.STALLED_RESOLVE_MS - 1)
    // A later window still waits for the stuck resolve.
    discovery.start()
    discovery.serviceFound(platform.browses.last(), Service("node-b"))
    assertEquals(1, platform.resolves.size)
    platform.advance(1)
    assertEquals(listOf("node-a", "node-b"), platform.resolves.map { it.first.name })
  }
}
