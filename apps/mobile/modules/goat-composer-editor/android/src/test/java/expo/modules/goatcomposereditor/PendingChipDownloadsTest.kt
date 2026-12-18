package expo.modules.goatcomposereditor

import org.junit.Assert.assertEquals
import org.junit.Test

class PendingChipDownloadsTest {
  @Test fun boundsUrlsAndCallbacksAndReleasesCapacityOnCompletion() {
    val pending = PendingChipDownloads<Int>(2, 2)
    assertEquals(PendingChipDownloads.Result.START, pending.add("a", 1))
    assertEquals(PendingChipDownloads.Result.WAIT, pending.add("a", 1))
    assertEquals(PendingChipDownloads.Result.WAIT, pending.add("a", 2))
    assertEquals(PendingChipDownloads.Result.DROPPED, pending.add("a", 3))
    assertEquals(PendingChipDownloads.Result.START, pending.add("b", 4))
    assertEquals(PendingChipDownloads.Result.DROPPED, pending.add("c", 5))
    assertEquals(setOf(1, 2), pending.remove("a"))
    assertEquals(PendingChipDownloads.Result.START, pending.add("c", 5))
  }
}
