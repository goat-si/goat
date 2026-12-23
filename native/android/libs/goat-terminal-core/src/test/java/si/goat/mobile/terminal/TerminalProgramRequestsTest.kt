package si.goat.mobile.terminal

import java.util.Base64
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** What a program in the terminal asks for: scrolling of its own, links on its text, and the clipboard. */
class TerminalProgramRequestsTest {
  private val bridge = TerminalKotlinBridge

  private fun screen(cols: Int = 20, rows: Int = 6, vararg output: String): Long =
    bridge.nativeCreate(cols, rows, 8, 16, 0xFFFFFF, 0x101010, 0x00FF00, intArrayOf(0x000000, 0xFF0000)).also { handle ->
      output.forEach { bridge.nativeFeed(handle, it.toByteArray()) }
    }

  private fun swipe(handle: Long, rows: Int, encoder: TerminalScrollEncoder = TerminalScrollEncoder()) =
    encoder.encode(bridge.nativeModes(handle), rows, col = 4, row = 2, cellWidth = 8, cellHeight = 16)

  private fun tap(handle: Long, col: Int, row: Int) = bridge.nativeTapTarget(handle, col, row)?.let(TerminalTap::decode)

  // ---- D4-NEW-17: swiping in a full-screen program ----

  @Test
  fun theShellScrollsItsOwnHistory() {
    assertNull(swipe(screen(output = arrayOf("$ ls\r\n")), 3))
  }

  @Test
  fun lessGetsArrowKeys() {
    val less = screen(output = arrayOf("\u001B[?1049h"))
    assertEquals("\u001B[B\u001B[B", swipe(less, 2))
    assertEquals("\u001B[A", swipe(less, -1))
    bridge.nativeFeed(less, "\u001B[?1h".toByteArray())
    assertEquals("application cursor keys", "\u001BOA", swipe(less, -1))
    bridge.nativeFeed(less, "\u001B[?1007l".toByteArray())
    assertEquals("the program turned it off", "", swipe(less, -1))
    bridge.nativeFeed(less, "\u001B[?1049l".toByteArray())
    assertNull("back in the shell", swipe(less, -1))
  }

  @Test
  fun tmuxGetsTheWheelWhereTheFingerIs() {
    val tmux = screen(output = arrayOf("\u001B[?1049h\u001B[?1000h\u001B[?1006h"))
    val finger = TerminalScrollEncoder()
    assertEquals("less than a notch", "", swipe(tmux, -2, finger))
    assertEquals("\u001B[<64;5;3M", swipe(tmux, -1, finger))
    assertEquals("\u001B[<65;5;3M\u001B[<65;5;3M", swipe(tmux, 6, finger))
    bridge.nativeFeed(tmux, "\u001B[?1006l".toByteArray())
    assertEquals("the oldest form", "\u001B[M" + Char(96) + Char(37) + Char(35), swipe(tmux, -3))
  }

  // ---- D4-NEW-18: links ----

  @Test
  fun aTapReadsTheWholeWrappedLine() {
    val url = "https://goat.si/a/very/long/path"
    val handle = screen(cols = 12, output = arrayOf("see $url ok\r\nnext"))
    for ((col, row) in listOf(5 to 0, 3 to 1, 2 to 2)) {
      val tap = checkNotNull(tap(handle, col, row))
      assertEquals("see $url ok", tap.line.trimEnd())
      assertEquals(row * 12 + col, tap.index)
    }
    assertEquals("next", tap(handle, 1, 4)?.line?.trimEnd())
  }

  @Test
  fun aTapFindsTheAddressAProgramAttached() {
    for (end in listOf("\u001B\\", "\u0007")) {
      val handle = screen(output = arrayOf("a \u001B]8;id=1;https://goat.si/7$end" + "링크\u001B]8;;$end b"))
      assertNull(tap(handle, 0, 0)?.link)
      assertEquals("https://goat.si/7", tap(handle, 2, 0)?.link)
      assertEquals("the right half of a wide letter", "https://goat.si/7", tap(handle, 5, 0)?.link)
      assertNull(tap(handle, 7, 0)?.link)
      assertEquals("a 링크 b", tap(handle, 2, 0)?.line?.trimEnd())
    }
  }

  // ---- BT-14: the clipboard ----

  private fun osc52(data: String, target: String = "c", end: String = "\u0007") = "\u001B]52;$target;$data$end"
  private fun base64(text: String) = Base64.getEncoder().encodeToString(text.toByteArray())

  @Test
  fun aProgramCanCopy() {
    val scanner = TerminalOsc52Scanner()
    assertEquals(listOf("한글 goat"), scanner.scan("x" + osc52(base64("한글 goat")) + "y"))
    assertEquals(listOf("st"), scanner.scan(osc52(base64("st"), end = "\u001B\\")))
    assertEquals("no target means the clipboard", listOf("t"), scanner.scan(osc52(base64("t"), target = "")))
    val whole = osc52(base64("in pieces"))
    assertEquals(listOf("in pieces"), whole.chunked(3).flatMap(scanner::scan))
    val most = "a".repeat(TerminalOsc52Scanner.MAX_BYTES)
    assertEquals(listOf(most), scanner.scan(osc52(base64(most))))
  }

  @Test
  fun nothingElseTouchesTheClipboard() {
    val scanner = TerminalOsc52Scanner()
    val refused = listOf(
      "a read" to osc52("?"),
      "emptying it" to osc52(""),
      "not base64" to osc52("%%%%"),
      "stray bits" to osc52("YR=="),
      "not text" to osc52(Base64.getEncoder().encodeToString(byteArrayOf(-1, -2))),
      "too large" to osc52(base64("a".repeat(TerminalOsc52Scanner.MAX_BYTES + 1))),
      "unknown target" to osc52(base64("x"), target = "z"),
      "cancelled" to "\u001B]52;c;" + base64("x") + "\u0018",
      "another command" to "\u001B]0;52;c;" + base64("x") + "\u0007",
    )
    for ((what, output) in refused) assertEquals(what, emptyList<String>(), scanner.scan(output))
    assertEquals("and the next copy still works", listOf("ok"), scanner.scan(osc52(base64("ok"))))
  }

  @Test
  fun aReadOfTheClipboardGetsNoAnswer() {
    val handle = screen()
    assertTrue(bridge.nativeFeed(handle, osc52("?").toByteArray()).isEmpty())
  }
}
