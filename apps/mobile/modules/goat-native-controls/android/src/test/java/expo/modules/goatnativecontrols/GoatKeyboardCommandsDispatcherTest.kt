package expo.modules.goatnativecontrols

import android.app.Activity
import android.view.KeyEvent
import android.view.View
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], manifest = Config.NONE)
class GoatKeyboardCommandsDispatcherTest {
  private val allCommands = setOf(
    "newTask",
    "focusSearch",
    "commandPalette",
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
    "thread.jump.9",
  )

  private fun keyDown(keyCode: Int, metaState: Int = 0): KeyEvent =
    KeyEvent(0L, 0L, KeyEvent.ACTION_DOWN, keyCode, 0, metaState)

  @Test
  fun mapsEnabledAppShortcutsAndIgnoresDisabledOrMetaModifiedKeys() {
    assertEquals(
      "commandPalette",
      GoatKeyboardCommandsDispatcher.commandFor(keyDown(KeyEvent.KEYCODE_K, KeyEvent.META_CTRL_ON), allCommands),
    )
    assertEquals(
      "focusSearch",
      GoatKeyboardCommandsDispatcher.commandFor(
        keyDown(KeyEvent.KEYCODE_K, KeyEvent.META_CTRL_ON),
        setOf("focusSearch"),
      ),
    )
    assertEquals(
      "newTask",
      GoatKeyboardCommandsDispatcher.commandFor(keyDown(KeyEvent.KEYCODE_N, KeyEvent.META_CTRL_ON), allCommands),
    )
    assertEquals(
      "back",
      GoatKeyboardCommandsDispatcher.commandFor(
        keyDown(KeyEvent.KEYCODE_LEFT_BRACKET, KeyEvent.META_CTRL_ON),
        allCommands,
      ),
    )
    assertEquals(
      "toggleSidebar",
      GoatKeyboardCommandsDispatcher.commandFor(
        keyDown(KeyEvent.KEYCODE_BACKSLASH, KeyEvent.META_CTRL_ON),
        allCommands,
      ),
    )
    assertEquals(
      "copyThreadReference",
      GoatKeyboardCommandsDispatcher.commandFor(
        keyDown(KeyEvent.KEYCODE_C, KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON),
        allCommands,
      ),
    )
    assertEquals(
      "cycleHost",
      GoatKeyboardCommandsDispatcher.commandFor(
        keyDown(KeyEvent.KEYCODE_H, KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON),
        allCommands,
      ),
    )
    assertEquals(
      "thread.jump.1",
      GoatKeyboardCommandsDispatcher.commandFor(keyDown(KeyEvent.KEYCODE_1, KeyEvent.META_CTRL_ON), allCommands),
    )
    assertEquals(
      "paletteDismiss",
      GoatKeyboardCommandsDispatcher.commandFor(keyDown(KeyEvent.KEYCODE_ESCAPE), allCommands),
    )
    assertNull(
      GoatKeyboardCommandsDispatcher.commandFor(
        keyDown(KeyEvent.KEYCODE_K, KeyEvent.META_CTRL_ON or KeyEvent.META_META_ON),
        allCommands,
      ),
    )
    assertNull(
      GoatKeyboardCommandsDispatcher.commandFor(keyDown(KeyEvent.KEYCODE_K, KeyEvent.META_CTRL_ON), emptySet()),
    )
  }

  @Test
  fun bypassesAppShortcutsWhileFocusedInsideTerminalContainer() {
    val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
    val firedCommands = mutableListOf<String>()
    val terminalReceivedKeys = mutableListOf<Int>()

    val terminalInput = EditText(activity).apply {
      isFocusableInTouchMode = true
      setOnKeyListener { _, keyCode, event ->
        if (event.action == KeyEvent.ACTION_DOWN) {
          terminalReceivedKeys += keyCode
          true
        } else {
          false
        }
      }
    }
    val terminalContainer = FrameLayout(activity).apply {
      contentDescription = "goat-terminal-pane-1"
      addView(terminalInput)
    }
    val otherInput = EditText(activity).apply {
      isFocusableInTouchMode = true
    }

    val root = object : LinearLayout(activity) {
      override fun dispatchKeyEvent(event: KeyEvent): Boolean =
        GoatKeyboardCommandsDispatcher.dispatch(
          root = this,
          event = event,
          enabledCommands = allCommands,
          onCommand = { firedCommands += it },
          superDispatch = { super.dispatchKeyEvent(it) },
        )
    }.apply {
      orientation = LinearLayout.VERTICAL
      addView(terminalContainer)
      addView(otherInput)
    }

    activity.setContentView(root)
    root.measure(
      View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY),
      View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.EXACTLY),
    )
    root.layout(0, 0, 1080, 1920)

    assertTrue(terminalInput.requestFocus())
    assertTrue(GoatKeyboardCommandsDispatcher.isFocusedInTerminal(root))

    assertTrue(root.dispatchKeyEvent(keyDown(KeyEvent.KEYCODE_K, KeyEvent.META_CTRL_ON)))
    assertTrue(root.dispatchKeyEvent(keyDown(KeyEvent.KEYCODE_N, KeyEvent.META_CTRL_ON)))
    assertTrue(root.dispatchKeyEvent(keyDown(KeyEvent.KEYCODE_LEFT_BRACKET, KeyEvent.META_CTRL_ON)))
    assertTrue(firedCommands.isEmpty())
    assertEquals(
      listOf(KeyEvent.KEYCODE_K, KeyEvent.KEYCODE_N, KeyEvent.KEYCODE_LEFT_BRACKET),
      terminalReceivedKeys,
    )

    assertTrue(otherInput.requestFocus())
    assertFalse(GoatKeyboardCommandsDispatcher.isFocusedInTerminal(root))

    assertTrue(root.dispatchKeyEvent(keyDown(KeyEvent.KEYCODE_K, KeyEvent.META_CTRL_ON)))
    assertTrue(root.dispatchKeyEvent(keyDown(KeyEvent.KEYCODE_N, KeyEvent.META_CTRL_ON)))
    assertEquals(listOf("commandPalette", "newTask"), firedCommands)
  }
}
