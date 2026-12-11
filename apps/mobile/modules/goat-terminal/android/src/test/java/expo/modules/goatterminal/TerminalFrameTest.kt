package expo.modules.goatterminal

import java.nio.ByteBuffer
import java.nio.ByteOrder
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class TerminalFrameTest {
  private fun snapshot(cols: Int, rows: Int, cells: List<String>): ByteArray {
    val texts = cells.map { it.toByteArray(Charsets.UTF_8) }
    val buffer = ByteBuffer.allocate(30 + texts.sumOf { 12 + it.size }).order(ByteOrder.LITTLE_ENDIAN)
    buffer.putInt(0x54563354).putShort(1).putShort(cols.toShort()).putShort(rows.toShort())
    buffer.putShort(1).putShort(0).put(1).put(1).put(0).put(0)
    buffer.putInt(0xFFFFFF).putInt(0x000000).putInt(0x00FF00)
    for ((index, text) in texts.withIndex()) {
      buffer.putInt(index).putInt(0x101010).putShort(0).putShort(text.size.toShort()).put(text)
    }
    return buffer.array()
  }

  @Test fun decodesCellTextIntoOneSharedBuffer() {
    val frame = TerminalFrame.decode(snapshot(3, 2, listOf("a", "", "한", "\uD83D\uDE00", "é", "z")))!!
    assertEquals(listOf("a", "", "한", "\uD83D\uDE00", "é", "z"), (0 until 6).map { frame.cellText(it) })
    // Surrogate pairs keep both chars, so drawText(chars, start, length) draws the same glyph a String would.
    assertEquals(2, frame.cellTextLength[3])
    assertEquals(0, frame.cellTextLength[1])
    assertEquals(3, frame.cellForegrounds[3])
  }

  @Test fun rejectsATruncatedSnapshot() {
    val bytes = snapshot(2, 1, listOf("a", "b"))
    assertNull(TerminalFrame.decode(bytes.copyOf(bytes.size - 1)))
  }
}
