package expo.modules.goatnativecontrols

import java.util.concurrent.Executor
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class NativeSuspensionTest {
  private class Recorder : SuspensionParticipant {
    val calls = mutableListOf<String>()
    override fun willResignActive() { calls += "resign" }
    override fun didEnterBackground() { calls += "background" }
    override fun willEnterForeground() { calls += "foreground" }
    override fun didBecomeActive() { calls += "active" }
    override val isQuiescent: Boolean get() = calls.lastOrNull() == "background"
  }

  /** Runs every queued call on the test thread, in order. */
  private class Inline : java.util.concurrent.Executor {
    override fun execute(command: Runnable) = command.run()
  }

  @Test fun noParticipantOnlyRecordsTheState() {
    val suspension = NativeSuspension(Inline())
    assertEquals(AppLifecycleState.BACKGROUND, suspension.currentState)
    suspension.willEnterForeground()
    suspension.didBecomeActive()
    assertEquals(AppLifecycleState.ACTIVE, suspension.currentState)
    suspension.willResignActive()
    assertEquals(AppLifecycleState.INACTIVE, suspension.currentState)
    suspension.didEnterBackground()
    assertEquals(AppLifecycleState.BACKGROUND, suspension.currentState)
    assertEquals(0, suspension.participantCount)
  }

  @Test fun aParticipantRegisteredBeforeTheFirstStartIsToldItIsInTheBackground() {
    val suspension = NativeSuspension(Inline())
    val recorder = Recorder()
    assertTrue(suspension.register(recorder))
    assertFalse(suspension.register(recorder))
    assertEquals(listOf("background"), recorder.calls)
    assertTrue(recorder.isQuiescent)
  }

  @Test fun aParticipantFollowsTheLifecycleInOrder() {
    val suspension = NativeSuspension(Inline())
    suspension.willEnterForeground()
    suspension.didBecomeActive()
    val recorder = Recorder()
    suspension.register(recorder)
    assertEquals(emptyList<String>(), recorder.calls)
    suspension.willResignActive()
    suspension.didEnterBackground()
    suspension.willEnterForeground()
    suspension.didBecomeActive()
    assertEquals(listOf("resign", "background", "foreground", "active"), recorder.calls)
    assertTrue(suspension.unregister(recorder))
    suspension.willResignActive()
    assertEquals(4, recorder.calls.size)
  }

  @Test fun aResignedParticipantRegisteringLateIsResigned() {
    val suspension = NativeSuspension(Inline())
    suspension.willEnterForeground()
    suspension.didBecomeActive()
    suspension.willResignActive()
    val recorder = Recorder()
    suspension.register(recorder)
    assertEquals(listOf("resign"), recorder.calls)
  }

  @Test fun registerCatchesUpBeforeItReturnsWithoutTheLifecycleThread() {
    // An executor that never runs anything: the catch-up must not depend on it.
    val suspension = NativeSuspension(Executor { })
    val recorder = Recorder()
    assertTrue(suspension.register(recorder))
    assertEquals(listOf("background"), recorder.calls)
  }

  @Test fun aThrowingParticipantIsReportedAndTheOthersStillRun() {
    val failures = mutableListOf<String>()
    val suspension = NativeSuspension(Inline()) { what, _ -> failures += what }
    suspension.willEnterForeground()
    suspension.didBecomeActive()
    val throwing = object : SuspensionParticipant {
      override fun willResignActive() {
        throw IllegalStateException("destroyed")
      }
      override fun didEnterBackground() = Unit
      override fun willEnterForeground() = Unit
      override fun didBecomeActive() = Unit
      override val isQuiescent: Boolean get() = true
    }
    val recorder = Recorder()
    suspension.register(throwing)
    suspension.register(recorder)
    suspension.willResignActive()
    assertEquals(listOf("willResignActive"), failures)
    assertEquals(listOf("resign"), recorder.calls)
  }

  @Test fun aParticipantWhoseCatchUpThrowsIsNotRegistered() {
    val failures = mutableListOf<String>()
    val suspension = NativeSuspension(Inline()) { what, _ -> failures += what }
    val throwing = object : SuspensionParticipant {
      override fun willResignActive() = Unit
      override fun didEnterBackground() {
        throw IllegalStateException("cannot close")
      }
      override fun willEnterForeground() = Unit
      override fun didBecomeActive() = Unit
      override val isQuiescent: Boolean get() = false
    }
    assertFalse(suspension.register(throwing))
    assertEquals(0, suspension.participantCount)
    assertEquals(listOf("didEnterBackground"), failures)
  }
}
