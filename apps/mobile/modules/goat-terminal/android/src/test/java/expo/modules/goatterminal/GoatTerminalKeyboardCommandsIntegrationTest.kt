package expo.modules.goatterminal

import android.app.Activity
import android.view.KeyEvent
import android.view.View
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import expo.modules.goatnativecontrols.GOAT_TERMINAL_VIEW_CLASS_NAME
import expo.modules.goatnativecontrols.GoatKeyboardCommandsDispatcher
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], manifest = Config.NONE)
class GoatTerminalKeyboardCommandsIntegrationTest {
  private val providerAlwaysEnabledCommands = setOf(
    "newTask",
    "commandPalette",
    "focusSearch",
    "back",
    "toggleSidebar",
    "copyThreadReference",
    "files",
    "cycleHost",
    "review",
    "terminal",
    "paletteNext",
    "palettePrevious",
    "paletteDismiss",
    "thread.jump.1",
  )

  private fun keyDown(keyCode: Int, metaState: Int = 0): KeyEvent =
    KeyEvent(0L, 0L, KeyEvent.ACTION_DOWN, keyCode, 0, metaState)

  @Test
  fun terminalClassNameMatchesKeyboardDispatcherConstant() {
    assertEquals(GoatTerminalView::class.java.name, GOAT_TERMINAL_VIEW_CLASS_NAME)
  }

  @Test
  fun focusedTerminalReceivesCtrlAndNavigationSequencesInsteadOfAppShortcuts() {
    val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
    val firedAppCommands = mutableListOf<String>()
    val terminalInputSequences = mutableListOf<String>()

    val terminalInput = EditText(activity).apply {
      setSingleLine(true)
      isFocusableInTouchMode = true
      setOnKeyListener(
        createTerminalHardwareKeyListener({ false }) { sequence ->
          terminalInputSequences += sequence
        },
      )
    }
    val terminalContainer = FrameLayout(activity).apply {
      contentDescription = "goat-terminal-session-1"
      addView(terminalInput)
    }
    val nonTerminalInput = EditText(activity).apply {
      isFocusableInTouchMode = true
    }

    val keyboardCommandsRoot = object : LinearLayout(activity) {
      override fun dispatchKeyEvent(event: KeyEvent): Boolean =
        GoatKeyboardCommandsDispatcher.dispatch(
          root = this,
          event = event,
          enabledCommands = providerAlwaysEnabledCommands,
          onCommand = { firedAppCommands += it },
          superDispatch = { super.dispatchKeyEvent(it) },
        )
    }.apply {
      orientation = LinearLayout.VERTICAL
      addView(terminalContainer)
      addView(nonTerminalInput)
    }

    activity.setContentView(keyboardCommandsRoot)
    keyboardCommandsRoot.measure(
      View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY),
      View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.EXACTLY),
    )
    keyboardCommandsRoot.layout(0, 0, 1080, 1920)

    // Focus inside terminal: Ctrl+K, Ctrl+N, Ctrl+[, Ctrl+\, Ctrl+C, Escape, Up/Down go to terminal.
    assertTrue(terminalInput.requestFocus())
    assertTrue(GoatKeyboardCommandsDispatcher.isFocusedInTerminal(keyboardCommandsRoot))

    val terminalKeyEvents = listOf(
      keyDown(KeyEvent.KEYCODE_K, KeyEvent.META_CTRL_ON),
      keyDown(KeyEvent.KEYCODE_N, KeyEvent.META_CTRL_ON),
      keyDown(KeyEvent.KEYCODE_LEFT_BRACKET, KeyEvent.META_CTRL_ON),
      keyDown(KeyEvent.KEYCODE_BACKSLASH, KeyEvent.META_CTRL_ON),
      keyDown(KeyEvent.KEYCODE_C, KeyEvent.META_CTRL_ON),
      keyDown(KeyEvent.KEYCODE_ESCAPE),
      keyDown(KeyEvent.KEYCODE_DPAD_UP),
      keyDown(KeyEvent.KEYCODE_DPAD_DOWN),
    )
    for (event in terminalKeyEvents) {
      assertTrue("terminal must consume keyCode=${event.keyCode}", keyboardCommandsRoot.dispatchKeyEvent(event))
    }

    assertTrue("app shortcuts must not fire while terminal has focus", firedAppCommands.isEmpty())
    assertEquals(
      listOf("\u000B", "\u000E", "\u001B", "\u001C", "\u0003", "\u001B", "\u001B[A", "\u001B[B"),
      terminalInputSequences,
    )

    // Move focus out of terminal: app shortcuts fire normally and terminal receives nothing more.
    terminalInputSequences.clear()
    assertTrue(nonTerminalInput.requestFocus())
    assertFalse(GoatKeyboardCommandsDispatcher.isFocusedInTerminal(keyboardCommandsRoot))

    assertTrue(keyboardCommandsRoot.dispatchKeyEvent(keyDown(KeyEvent.KEYCODE_K, KeyEvent.META_CTRL_ON)))
    assertTrue(keyboardCommandsRoot.dispatchKeyEvent(keyDown(KeyEvent.KEYCODE_N, KeyEvent.META_CTRL_ON)))
    assertTrue(keyboardCommandsRoot.dispatchKeyEvent(keyDown(KeyEvent.KEYCODE_LEFT_BRACKET, KeyEvent.META_CTRL_ON)))
    assertTrue(
      keyboardCommandsRoot.dispatchKeyEvent(
        keyDown(KeyEvent.KEYCODE_C, KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON),
      ),
    )
    assertTrue(
      keyboardCommandsRoot.dispatchKeyEvent(
        keyDown(KeyEvent.KEYCODE_H, KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON),
      ),
    )
    assertTrue(keyboardCommandsRoot.dispatchKeyEvent(keyDown(KeyEvent.KEYCODE_1, KeyEvent.META_CTRL_ON)))
    assertEquals(
      listOf("commandPalette", "newTask", "back", "copyThreadReference", "cycleHost", "thread.jump.1"),
      firedAppCommands,
    )
    assertTrue(terminalInputSequences.isEmpty())
  }
}
