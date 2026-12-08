package expo.modules.goatcomposereditor

import android.text.SpannableStringBuilder
import android.view.View
import android.view.inputmethod.BaseInputConnection
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], manifest = Config.NONE)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ComposerImeTest {
  @Test
  fun detectsAndClearsKoreanComposingSpansWithoutCorruptingText() {
    val editable = SpannableStringBuilder("안녕")
    assertFalse(hasActiveComposingSpan(editable))

    BaseInputConnection.setComposingSpans(editable)
    assertTrue(hasActiveComposingSpan(editable))

    clearComposingSpansForControlledReset(editable)
    assertFalse(hasActiveComposingSpan(editable))
    assertEquals("안녕", editable.toString())
  }

  @Test
  fun suppressesSelectionEventWhileTextEditIsPendingAfterTextChanged() {
    assertFalse(shouldEmitPureSelectionChange("한글", "한"))
    assertTrue(shouldEmitPureSelectionChange("한글", "한글"))
  }

  @Test
  fun skipsContentSizeBeforeLayoutAndReportsTrueMultilineLayoutHeight() {
    val editor = SelectionAwareEditText(RuntimeEnvironment.getApplication()).apply {
      textSize = 16f
      setText("line one")
    }
    assertNull(resolveLaidOutContentSize(editor.layout))

    editor.measure(
      View.MeasureSpec.makeMeasureSpec(300, View.MeasureSpec.EXACTLY),
      View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED),
    )
    editor.layout(0, 0, 300, editor.measuredHeight)
    val singleLine = requireNotNull(resolveLaidOutContentSize(editor.layout))
    assertTrue(singleLine.first > 0)
    assertTrue(singleLine.second > 0)

    editor.setText("line one\nline two")
    editor.measure(
      View.MeasureSpec.makeMeasureSpec(300, View.MeasureSpec.EXACTLY),
      View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED),
    )
    editor.layout(0, 0, 300, editor.measuredHeight)
    val twoLines = requireNotNull(resolveLaidOutContentSize(editor.layout))
    assertEquals(0, twoLines.first)
    assertNotNull(editor.layout)
    assertTrue(twoLines.second > singleLine.second)
  }
}
