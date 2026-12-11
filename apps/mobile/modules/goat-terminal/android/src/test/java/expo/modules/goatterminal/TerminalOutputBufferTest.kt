package expo.modules.goatterminal

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test

class TerminalOutputBufferTest {
  @Test fun trimsTheReplayToItsNewestBytesOnACharacterBoundary() {
    val output = TerminalOutputBuffer()
    output.write("x".repeat(40_000).toByteArray(), reset = false)
    output.write("한".repeat(10).toByteArray(), reset = false)
    output.trimTo(16)
    // 16 bytes would split a 3-byte character: the partial one is dropped.
    assertArrayEquals("한".repeat(5).toByteArray(), output.data)
    output.write("y".toByteArray(), reset = false)
    assertEquals("한".repeat(5) + "y", String(output.data))
  }

  @Test fun trimmingBelowTheLimitKeepsEverything() {
    val output = TerminalOutputBuffer()
    output.write("hello".toByteArray(), reset = false)
    output.trimTo(1024)
    assertEquals("hello", String(output.data))
  }
}
