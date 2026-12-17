package expo.modules.goatnativecontrols

import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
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

  @Test fun foregroundDoesNotBlockWhileEmitIsInFlight() {
    val scheduled = mutableListOf<() -> Unit>()
    val emitEntered = CountDownLatch(1)
    val releaseEmit = CountDownLatch(1)
    val timer = BackgroundQuiesce(
      schedule = { _, work ->
        scheduled.add(work)
        val cancel: () -> Unit = {}
        cancel
      },
      emit = {
        emitEntered.countDown()
        releaseEmit.await(5, TimeUnit.SECONDS)
      },
    )
    timer.background()
    val emitThread = Thread { scheduled[0]() }
    emitThread.start()
    var fgThread: Thread? = null
    try {
      assertTrue("scheduled mark should enter emit", emitEntered.await(5, TimeUnit.SECONDS))
      val foregroundDone = CountDownLatch(1)
      fgThread = Thread {
        timer.foreground()
        foregroundDone.countDown()
      }.also { it.start() }
      assertTrue(
        "foreground() on the main thread must not block while emit() is in flight",
        foregroundDone.await(1, TimeUnit.SECONDS),
      )
    } finally {
      releaseEmit.countDown()
      emitThread.join(5000)
      fgThread?.join(5000)
    }
  }

  @Test fun destroyDoesNotBlockWhileEmitIsInFlight() {
    val scheduled = mutableListOf<() -> Unit>()
    val emitEntered = CountDownLatch(1)
    val releaseEmit = CountDownLatch(1)
    val timer = BackgroundQuiesce(
      schedule = { _, work ->
        scheduled.add(work)
        val cancel: () -> Unit = {}
        cancel
      },
      emit = {
        emitEntered.countDown()
        releaseEmit.await(5, TimeUnit.SECONDS)
      },
    )
    timer.background()
    val emitThread = Thread { scheduled[0]() }
    emitThread.start()
    var destroyThread: Thread? = null
    try {
      assertTrue("scheduled mark should enter emit", emitEntered.await(5, TimeUnit.SECONDS))
      val destroyDone = CountDownLatch(1)
      destroyThread = Thread {
        timer.destroy()
        destroyDone.countDown()
      }.also { it.start() }
      assertTrue(
        "destroy() must not block while emit() is in flight",
        destroyDone.await(1, TimeUnit.SECONDS),
      )
    } finally {
      releaseEmit.countDown()
      emitThread.join(5000)
      destroyThread?.join(5000)
    }
  }
}
