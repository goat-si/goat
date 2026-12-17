package expo.modules.goatnativecontrols

import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class PenDirectHintOwnershipTest {
  private val registry = PenDirectHintOwnership()
  private val provider = object : PenDirectHintProvider {
    override fun dialToken(nodeId: String) = nodeId
    override fun sharedHints(token: String, nodeId: String, noisePubB64: String) = token
    override fun observeShared(token: String, nodeId: String, noisePubB64: String, phonePubB64: String, winner: String, raced: String, refused: Boolean) = token
    override fun completeShared(reservation: String, token: String, nodeId: String, noisePubB64: String, phonePubB64: String, answered: Boolean, direct: String, relays: String) {}
    override fun forget(nodeId: String) {}
    override fun forgetStoredBefore(nodeId: String, atMs: Long) {}
    override fun clear() {}
    override fun noteNetworkChanged() {}
  }

  @Test fun failedClaimCanRetryAndModuleRecreationKeepsTheSameStore() {
    assertNull(registry.claimRust { error("cannot open") })
    assertEquals(PenDirectHintOwnership.Owner.UNDECIDED, registry.owner)
    assertSame(provider, registry.claimRust { provider })
    assertSame(provider, registry.claimRust { error("reopened") })
    assertSame(provider, registry.resolveForGo())
    assertSame(provider, registry.rustProvider)
    assertEquals(PenDirectHintOwnership.Owner.RUST, registry.owner)
  }

  @Test fun goFirstNeverOpensRust() {
    assertNull(registry.resolveForGo())
    var opened = false
    assertNull(registry.claimRust { opened = true; provider })
    assertEquals(false, opened)
    assertNull(registry.rustProvider)
    assertEquals(PenDirectHintOwnership.Owner.GO, registry.owner)
  }

  @Test fun resolveDuringClaimSeesThePublishedStore() {
    val started = CountDownLatch(1)
    val resolving = CountDownLatch(1)
    val executor = Executors.newSingleThreadExecutor()
    try {
      val result = executor.submit<PenDirectHintProvider?> {
        registry.claimRust {
          started.countDown()
          check(resolving.await(5, TimeUnit.SECONDS))
          provider
        }
      }
      assertTrue(started.await(5, TimeUnit.SECONDS))
      resolving.countDown()
      assertSame(provider, registry.resolveForGo())
      assertSame(provider, result.get(5, TimeUnit.SECONDS))
    } finally {
      executor.shutdownNow()
    }
  }
}
