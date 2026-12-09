package expo.modules.goatterminal

import android.app.Activity
import android.os.Looper
import android.text.InputType
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.widget.EditText
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], manifest = Config.NONE)
class TerminalTextInputTest {
  private val del = TerminalTextInputMirror.DELETE

  private class Harness(readOnly: Boolean = false) {
    val sent = mutableListOf<String>()
    val field: EditText
    lateinit var watcher: TerminalTextInputWatcher
    val connection: InputConnection

    init {
      val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
      // GoatTerminalView's field wraps its input connection the same way.
      field = object : EditText(activity) {
        override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection? =
          super.onCreateInputConnection(outAttrs)?.let { connection ->
            // The window can ask for a connection before the watcher below exists.
            if (this@Harness::watcher.isInitialized) watcher.wrap(connection) else connection
          }
      }.apply {
        setSingleLine(true)
        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
      }
      activity.setContentView(field)
      watcher = TerminalTextInputWatcher(field, { readOnly }) { sent += it }
      field.addTextChangedListener(watcher)
      connection = field.onCreateInputConnection(EditorInfo())!!
    }

    fun idle() = shadowOf(Looper.getMainLooper()).idle()

    val bytes: String get() = sent.joinToString("")
  }

  @Test
  fun gboardKoreanSyllableReachesThePtyAsTheKeyboardBuildsIt() {
    val harness = Harness()
    harness.connection.setComposingText("ㅎ", 1)
    harness.connection.setComposingText("하", 1)
    harness.connection.setComposingText("한", 1)
    harness.idle()
    // Still composing: the field keeps the syllable so the keyboard can extend it.
    assertEquals("한", harness.field.text.toString())
    harness.connection.finishComposingText()
    harness.idle()
    assertEquals("ㅎ" + del + "하" + del + "한", harness.bytes)
    assertEquals("", harness.field.text.toString())
  }

  @Test
  fun nextSyllableTakesTheFinalConsonantWithoutResendingCommittedText() {
    val harness = Harness()
    harness.connection.setComposingText("한", 1)
    // Gboard: 한 + ㅏ commits 하 and composes 나 in one batch edit.
    harness.connection.beginBatchEdit()
    harness.connection.setComposingText("하", 1)
    harness.connection.finishComposingText()
    harness.connection.setComposingText("나", 1)
    harness.connection.endBatchEdit()
    harness.idle()
    harness.connection.finishComposingText()
    harness.idle()
    assertEquals("한" + del + "하" + "나", harness.bytes)
    assertEquals("", harness.field.text.toString())
  }

  @Test
  fun backspaceInsideACompositionRemovesOneJamo() {
    val harness = Harness()
    harness.connection.setComposingText("한", 1)
    harness.connection.setComposingText("하", 1)
    harness.connection.setComposingText("", 1)
    harness.idle()
    assertEquals("한" + del + "하" + del, harness.bytes)
  }

  @Test
  fun japaneseKanaConvertToKanjiOnCommit() {
    val harness = Harness()
    harness.connection.setComposingText("に", 1)
    harness.connection.setComposingText("にほん", 1)
    harness.connection.commitText("日本", 1)
    harness.idle()
    assertEquals("に" + "ほん" + del.repeat(3) + "日本", harness.bytes)
    assertEquals("", harness.field.text.toString())
  }

  @Test
  fun latinKeysAreSentOnceEach() {
    val harness = Harness()
    harness.connection.commitText("l", 1)
    harness.idle()
    harness.connection.commitText("s", 1)
    harness.idle()
    assertEquals("ls", harness.bytes)
    assertEquals("", harness.field.text.toString())
  }

  @Test
  fun resetDropsTheCompositionWithoutSendingIt() {
    val harness = Harness()
    harness.connection.setComposingText("ㅎ", 1)
    harness.watcher.reset()
    harness.connection.commitText("a", 1)
    harness.idle()
    assertEquals("ㅎ" + "a", harness.bytes)
  }

  @Test
  fun softBackspaceAfterTheFieldWasClearedStillReachesThePty() {
    val harness = Harness()
    harness.connection.commitText("a", 1)
    harness.idle()
    assertEquals("", harness.field.text.toString())
    // Gboard deletes through the connection; the committed "a" is no longer in the field.
    harness.connection.deleteSurroundingText(1, 0)
    harness.connection.deleteSurroundingTextInCodePoints(1, 0)
    assertEquals("a" + del + del, harness.bytes)
  }

  @Test
  fun softBackspaceOnTextStillInTheFieldIsSentOnce() {
    val harness = Harness()
    harness.connection.commitText("ab", 1)
    harness.connection.deleteSurroundingText(1, 0)
    harness.idle()
    assertEquals("ab" + del, harness.bytes)
  }

  @Test
  fun readOnlySendsNothing() {
    val harness = Harness(readOnly = true)
    harness.connection.setComposingText("한", 1)
    harness.connection.finishComposingText()
    harness.idle()
    assertEquals("", harness.bytes)
  }
}
