package expo.modules.goatterminal

import android.view.KeyEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], manifest = Config.NONE)
class TerminalHardwareKeyEncoderTest {
  private fun keyDown(keyCode: Int, metaState: Int = 0) =
    KeyEvent(0L, 0L, KeyEvent.ACTION_DOWN, keyCode, 0, metaState)

  @Test
  fun encodesNavigationEscapeAndTabSequences() {
    assertEquals("\u001B", TerminalHardwareKeyEncoder.sequence(KeyEvent.KEYCODE_ESCAPE, keyDown(KeyEvent.KEYCODE_ESCAPE)))
    assertEquals("\u001B[A", TerminalHardwareKeyEncoder.sequence(KeyEvent.KEYCODE_DPAD_UP, keyDown(KeyEvent.KEYCODE_DPAD_UP)))
    assertEquals("\u001B[B", TerminalHardwareKeyEncoder.sequence(KeyEvent.KEYCODE_DPAD_DOWN, keyDown(KeyEvent.KEYCODE_DPAD_DOWN)))
    assertEquals("\u001B[C", TerminalHardwareKeyEncoder.sequence(KeyEvent.KEYCODE_DPAD_RIGHT, keyDown(KeyEvent.KEYCODE_DPAD_RIGHT)))
    assertEquals("\u001B[D", TerminalHardwareKeyEncoder.sequence(KeyEvent.KEYCODE_DPAD_LEFT, keyDown(KeyEvent.KEYCODE_DPAD_LEFT)))
    assertEquals("\t", TerminalHardwareKeyEncoder.sequence(KeyEvent.KEYCODE_TAB, keyDown(KeyEvent.KEYCODE_TAB)))
    assertEquals(
      "\u001B[Z",
      TerminalHardwareKeyEncoder.sequence(
        KeyEvent.KEYCODE_TAB,
        keyDown(KeyEvent.KEYCODE_TAB, KeyEvent.META_SHIFT_ON),
      ),
    )
    assertEquals("\u007F", TerminalHardwareKeyEncoder.sequence(KeyEvent.KEYCODE_DEL, keyDown(KeyEvent.KEYCODE_DEL)))
    assertEquals("\u001B[3~", TerminalHardwareKeyEncoder.sequence(KeyEvent.KEYCODE_FORWARD_DEL, keyDown(KeyEvent.KEYCODE_FORWARD_DEL)))
    assertEquals("\u001B[H", TerminalHardwareKeyEncoder.sequence(KeyEvent.KEYCODE_MOVE_HOME, keyDown(KeyEvent.KEYCODE_MOVE_HOME)))
    assertEquals("\u001B[F", TerminalHardwareKeyEncoder.sequence(KeyEvent.KEYCODE_MOVE_END, keyDown(KeyEvent.KEYCODE_MOVE_END)))
    assertEquals("\u001B[5~", TerminalHardwareKeyEncoder.sequence(KeyEvent.KEYCODE_PAGE_UP, keyDown(KeyEvent.KEYCODE_PAGE_UP)))
    assertEquals("\u001B[6~", TerminalHardwareKeyEncoder.sequence(KeyEvent.KEYCODE_PAGE_DOWN, keyDown(KeyEvent.KEYCODE_PAGE_DOWN)))
  }

  @Test
  fun encodesControlCharactersMatchingIos() {
    assertEquals(
      "\u0003",
      TerminalHardwareKeyEncoder.sequence(
        KeyEvent.KEYCODE_C,
        keyDown(KeyEvent.KEYCODE_C, KeyEvent.META_CTRL_ON),
      ),
    )
    assertEquals(
      "\u0000",
      TerminalHardwareKeyEncoder.sequence(
        KeyEvent.KEYCODE_SPACE,
        keyDown(KeyEvent.KEYCODE_SPACE, KeyEvent.META_CTRL_ON),
      ),
    )
    assertEquals(
      "\u001B",
      TerminalHardwareKeyEncoder.sequence(
        KeyEvent.KEYCODE_LEFT_BRACKET,
        keyDown(KeyEvent.KEYCODE_LEFT_BRACKET, KeyEvent.META_CTRL_ON),
      ),
    )
    assertEquals(
      "\u001F",
      TerminalHardwareKeyEncoder.sequence(
        KeyEvent.KEYCODE_MINUS,
        keyDown(KeyEvent.KEYCODE_MINUS, KeyEvent.META_CTRL_ON),
      ),
    )
    assertNull(
      TerminalHardwareKeyEncoder.sequence(
        KeyEvent.KEYCODE_C,
        KeyEvent(0L, 0L, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_C, 0, KeyEvent.META_CTRL_ON),
      ),
    )
  }
}
