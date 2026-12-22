package si.goat.mobile.terminal

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class TerminalKotlinBridgeTest {
  private val bridge = TerminalKotlinBridge

  private inner class Screen(cols: Int = 20, rows: Int = 6) {
    val handle = bridge.nativeCreate(cols, rows, 8, 16, 0xFFFFFF, 0x101010, 0x00FF00, intArrayOf(0x000000, 0xFF0000))

    fun feed(text: String): String = String(bridge.nativeFeed(handle, text.toByteArray()))
    fun frame() = TerminalFrame.decode(bridge.nativeSnapshot(handle))!!
    fun lines() = frame().screenText().split("\n")
    fun cursor() = frame().run { cursorX to cursorY }
  }

  @Test
  fun placesTextByRowAndColumn() {
    val screen = Screen()
    screen.feed("\u001B[3;5Hthree\u001B[1;1Hone\u001B[2B\u001B[Gx\u001B[A\u001B[10Gy")
    assertEquals(listOf("one", "         y", "x   three", "", "", ""), screen.lines())
    assertEquals(10 to 1, screen.cursor())
  }

  @Test
  fun theAlternateScreenLeavesTheShellAsItWas() {
    val screen = Screen()
    screen.feed("$ vim notes")
    screen.feed("\u001B[?1049h\u001B[2J\u001B[H~\r\n~\u001B[6;1H-- INSERT --")
    assertEquals(listOf("~", "~", "", "", "", "-- INSERT --"), screen.lines())
    bridge.nativeScroll(screen.handle, -3)
    assertEquals("a full-screen program has no scrollback", "~", screen.lines()[0])
    screen.feed("\u001B[?1049l")
    assertEquals("$ vim notes", screen.lines()[0])
    assertEquals(11 to 0, screen.cursor())
  }

  @Test
  fun scrollsOnlyInsideTheScrollRegion() {
    val screen = Screen(rows = 5)
    screen.feed("top\u001B[5;1Hbar\u001B[2;4r\u001B[2;1Ha\r\nb\r\nc\r\nd")
    assertEquals(listOf("top", "b", "c", "d", "bar"), screen.lines())
    screen.feed("\u001B[2;1H\u001BM")
    assertEquals(listOf("top", "", "b", "c", "bar"), screen.lines())
    screen.feed("\u001B[3;1H\u001B[L")
    assertEquals(listOf("top", "", "", "b", "bar"), screen.lines())
    screen.feed("\u001B[2M")
    assertEquals(listOf("top", "", "", "", "bar"), screen.lines())
  }

  @Test
  fun erasesInsertsAndDeletesCells() {
    val screen = Screen()
    screen.feed("abcdef\u001B[3G\u001B[2P")
    assertEquals("abef", screen.lines()[0])
    screen.feed("\u001B[2@")
    assertEquals("ab  ef", screen.lines()[0])
    screen.feed("\u001B[X\u001B[1K")
    assertEquals("    ef", screen.lines()[0])
    screen.feed("\u001B[5G\u001B[K")
    assertEquals("", screen.lines()[0])
  }

  @Test
  fun drawsBoxesWithTheLineDrawingSet() {
    val screen = Screen()
    screen.feed("\u001B(0lqk\u001B(Blqk\u000E\u001B)0x\u000Fx")
    assertEquals("┌─┐lqk│x", screen.lines()[0])
  }

  @Test
  fun keepsWideTextWholeAcrossChunksAndEdges() {
    val screen = Screen(cols = 5)
    val bytes = "한글이".toByteArray()
    for (byte in bytes) bridge.nativeFeed(screen.handle, byteArrayOf(byte))
    assertEquals("the third glyph does not fit in five columns", listOf("한글", "이"), screen.lines().take(2))
    val row = screen.frame().rowText(0)
    assertEquals("both halves point at the glyph", listOf(0, 0, 1, 1, 2), row.columnStarts.toList())
    screen.feed("\u001B[1;2Hx")
    assertEquals("half a glyph is no glyph", " x글", screen.lines()[0])
    screen.feed("\u001B[3;1H👩\u200D💻!")
    assertEquals("👩\u200D💻!", screen.lines()[2])
  }

  @Test
  fun wrapsLateAndScrollsIntoHistory() {
    val screen = Screen(cols = 4, rows = 2)
    screen.feed("abcd")
    assertEquals("the cursor waits at the edge", 3 to 0, screen.cursor())
    screen.feed("e\r\nf\r\ng")
    assertEquals(listOf("f", "g"), screen.lines())
    bridge.nativeScroll(screen.handle, -10)
    assertEquals(listOf("abcd", "e"), screen.lines())
    assertFalse("the cursor is below the view", screen.frame().cursorVisible)
    screen.feed("\r\nh")
    assertEquals("reading old output is not interrupted", listOf("abcd", "e"), screen.lines())
    bridge.nativeScroll(screen.handle, 1_000_000)
    assertEquals(listOf("g", "h"), screen.lines())
  }

  @Test
  fun answersWhatProgramsAsk() {
    val screen = Screen()
    assertEquals("\u001B[3;5R", screen.feed("\u001B[3;5H\u001B[6n"))
    assertEquals("\u001B[0n", screen.feed("\u001B[5n"))
    assertEquals("\u001B[?62;22c", screen.feed("\u001B[c"))
    assertEquals("\u001B]11;rgb:1010/1010/1010\u001B\\", screen.feed("\u001B]11;?\u0007"))
    assertEquals("a title is not a question", "", screen.feed("\u001B]0;shell\u001B\\ok"))
    assertEquals("ok", screen.lines()[2].trim())
  }

  @Test
  fun colorsAndAttributesReachTheCells() {
    val screen = Screen()
    screen.feed("\u001B[31;1ma\u001B[0;38;5;196mb\u001B[38:2::1:2:3mc\u001B[0;7md\u001B[0;44m\u001B[K")
    val frame = screen.frame()
    assertEquals("the theme's red", 0xFFFF0000.toInt(), frame.cellForegrounds[0])
    assertTrue(frame.cellFlags[0] and TerminalCanvasView.FLAG_BOLD != 0)
    assertEquals(0xFFFF0000.toInt(), frame.cellForegrounds[1])
    assertEquals(0xFF010203.toInt(), frame.cellForegrounds[2])
    assertEquals("inverse", 0xFF101010.toInt() to 0xFFFFFFFF.toInt(), frame.cellForegrounds[3] to frame.cellBackgrounds[3])
    assertNotEquals("erasing paints with the background", frame.background, frame.cellBackgrounds[10])
  }

  @Test
  fun resizingKeepsTheCursorLineAndTheAlternateScreensShell() {
    val screen = Screen(cols = 10, rows = 4)
    screen.feed("1\r\n2\r\n3\r\n4")
    bridge.nativeResize(screen.handle, 10, 2, 8, 16)
    assertEquals(listOf("3", "4"), screen.lines())
    bridge.nativeResize(screen.handle, 6, 4, 8, 16)
    assertEquals(listOf("1", "2", "3", "4"), screen.lines())
    screen.feed("\u001B[?1049h\u001B[Hfull")
    bridge.nativeResize(screen.handle, 8, 2, 8, 16)
    screen.feed("\u001B[?1049l")
    assertEquals(listOf("3", "4"), screen.lines())
    assertEquals(1 to 1, screen.cursor())
  }

  @Test
  fun selectsWordsAndCopiesWrappedLinesAsOne() {
    val screen = Screen(cols = 8, rows = 3)
    screen.feed("say hello-world now")
    assertTrue(bridge.nativeSelectWordAt(screen.handle, 5, 0))
    assertEquals("hell", String(bridge.nativeGetSelectionText(screen.handle)!!))
    assertTrue(screen.frame().cellFlags[5] and TerminalCanvasView.FLAG_SELECTED != 0)
    bridge.nativeSelectAll(screen.handle)
    assertEquals("say hello-world now", String(bridge.nativeGetSelectionText(screen.handle)!!))
    bridge.nativeClearSelection(screen.handle)
    assertEquals(null, bridge.nativeGetSelectionText(screen.handle))
  }

  @Test
  fun survivesBrokenInput() {
    val screen = Screen(cols = 3, rows = 2)
    screen.feed("\u001B[999;999H\u001B[999A\u001B[0;0r\u001B[9;1r\u001B[99999999999m\u001B[;;;H\u001B[999@\u001B[999L\u001B[?;h\u001B#8")
    assertEquals(listOf("EEE", "EEE"), screen.lines())
    bridge.nativeFeed(screen.handle, byteArrayOf(0xC3.toByte(), 0x28, 0xFF.toByte(), 0xE0.toByte(), 0x80.toByte(), 0x80.toByte()))
    bridge.nativeResize(screen.handle, 1, 1, 8, 16)
    screen.feed("한a\tb\b\b")
    screen.frame()
    bridge.nativeDestroy(screen.handle)
    assertArrayEquals("a closed terminal is quiet", ByteArray(0), bridge.nativeSnapshot(screen.handle))
  }

  @Test
  fun standsInWhereTheNativeLibraryIsAbsent() {
    assertTrue(TerminalNativeBridges.nativeLoadError is LinkageError)
    assertEquals(TerminalKotlinBridge, TerminalNativeBridges.available())
  }
}
