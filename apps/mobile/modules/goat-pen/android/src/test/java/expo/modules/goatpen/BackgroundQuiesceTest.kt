package expo.modules.goatpen

import org.junit.Assert.assertEquals
import org.junit.Test

class BackgroundQuiesceTest {
  @Test fun backgroundMarksAndCancellation() {
    data class Job(val delay: Long, val run: () -> Unit, var cancelled: Boolean = false)
    val jobs = mutableListOf<Job>()
    val emitted = mutableListOf<Long>()
    val timer = BackgroundQuiesce({ delay, work ->
      val job = Job(delay, work)
      jobs.add(job)
      val cancel: () -> Unit = { job.cancelled = true }
      cancel
    }, { emitted.add(it) })
    timer.background()
    assertEquals(listOf(10000L, 30000L), jobs.map { it.delay })
    jobs[0].run()
    timer.foreground()
    jobs[1].run() // A cancelled callback can still race with foreground.
    assertEquals(listOf(10000L), emitted)
    timer.background()
    timer.foreground()
    timer.background()
    jobs[2].run()
    jobs[3].run()
    jobs[4].run()
    jobs[5].run()
    assertEquals(listOf(10000L, 10000L, 30000L), emitted)
    timer.destroy()
    timer.background()
    assertEquals(6, jobs.size)
  }
}
