package expo.modules.goatpenrs

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class GoatPenRsServiceGroupsTest {
  private val core = listOf("onTransportActivity", "onCoreError")

  @Test
  fun registersTheFourGroupsTheJsSwitchKnows() {
    assertEquals(listOf("pairing", "httpMedia", "sleep", "outbox"), GoatPenRsServiceGroups.all.map { it.id })
    assertEquals(listOf("Pairing", "HttpMedia", "Sleep", "Outbox"), GoatPenRsServiceGroups.all.map { it.jsName })
    assertTrue(GoatPenRsServiceGroups.all.all { it.rustVersion >= 0 })
  }

  @Test
  fun declaresCoreEventsFirstThenEachGroupsEvents() {
    val groups = listOf(
      GoatPenRsServiceGroup("pairing", "Pairing", 1, listOf("onPairingProgress")),
      GoatPenRsServiceGroup("httpMedia", "HttpMedia", 0),
      GoatPenRsServiceGroup("sleep", "Sleep", 1, listOf("onSleepWake", "onSleepError")),
    )
    assertArrayEquals(
      arrayOf("onTransportActivity", "onCoreError", "onPairingProgress", "onSleepWake", "onSleepError"),
      GoatPenRsServiceGroups.events(core, groups),
    )
    assertArrayEquals(core.toTypedArray(), GoatPenRsServiceGroups.events(core, emptyList()))
  }

  @Test
  fun refusesAnEventDeclaredTwice() {
    val clash = listOf(GoatPenRsServiceGroup("pairing", "Pairing", 1, listOf("onCoreError")))
    val error = assertThrows(IllegalStateException::class.java) { GoatPenRsServiceGroups.events(core, clash) }
    assertTrue(error.message!!.contains("onCoreError"))
    val twoGroups = listOf(
      GoatPenRsServiceGroup("pairing", "Pairing", 1, listOf("onProgress")),
      GoatPenRsServiceGroup("sleep", "Sleep", 1, listOf("onProgress")),
    )
    assertThrows(IllegalStateException::class.java) { GoatPenRsServiceGroups.events(core, twoGroups) }
  }

  @Test
  fun theRegisteredGroupsDeclareNoClashingEvents() {
    val module = GoatPenRsServiceGroups.events(GOAT_PEN_RS_CORE_EVENTS)
    assertEquals(module.toSet().size, module.size)
    assertEquals(GOAT_PEN_RS_CORE_EVENTS, module.take(GOAT_PEN_RS_CORE_EVENTS.size))
  }
}
