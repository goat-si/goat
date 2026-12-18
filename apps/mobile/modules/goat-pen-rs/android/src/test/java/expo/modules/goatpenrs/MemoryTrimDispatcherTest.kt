package expo.modules.goatpenrs

import org.junit.Assert.assertEquals
import org.junit.Test

class MemoryTrimDispatcherTest {
  @Test fun pressureCallsEachTargetOnceButLowerLevelsDoNot() {
    var first = 0
    var second = 0
    val dispatcher = MemoryTrimDispatcher(listOf({ first++ }, { second++ }))
    dispatcher.trim(9)
    assertEquals(0, first)
    for (level in listOf(10, 15, 20, 80)) dispatcher.trim(level)
    assertEquals(4, first)
    assertEquals(4, second)
  }
}
