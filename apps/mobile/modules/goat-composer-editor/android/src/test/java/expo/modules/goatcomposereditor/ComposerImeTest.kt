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
  fun appliesASendClearBehindUnrenderedNativeEvents() {
    // Send clears the box while a caret or keyboard event is still on its way to JS.
    assertTrue(shouldApplyControlledDocument(true, 4, 5, false, false))
    assertTrue(shouldApplyControlledDocument(true, 4, 5, true, false))
    // Without a replacement a lagging render stays rejected, as does a mismatched echo.
    assertFalse(shouldApplyControlledDocument(false, 4, 5, false, false))
    assertFalse(shouldApplyControlledDocument(false, 5, 5, true, false))
    assertTrue(shouldApplyControlledDocument(false, 5, 5, true, true))
    assertTrue(shouldApplyControlledDocument(false, 5, 5, false, false))
  }

  @Test
  fun keepsOnlyTypingAppendedAfterTheTextJsSent() {
    assertEquals(" 다음", typingAfterReplaceBase("보냈다", "보냈다 다음"))
    assertNull(typingAfterReplaceBase("보냈다", "보냈다"))
    assertNull(typingAfterReplaceBase("보냈다", "X보냈다"))
  }

  @Test
  fun deferredImeSelectionYieldsToNewerUserCursorMoveAndAppliesOnComposingFinish() {
    // User cursor move after composition ends supersedes a stale deferred selection.
    assertNull(
      resolveDeferredSelectionToApply(
        deferredSelection = 2 to 2,
        deferredSelectionValue = "한글",
        currentText = "한글",
        applyDeferredSelection = false,
      ),
    )
    // Text mutation after composition also discards a stale deferred selection.
    assertNull(
      resolveDeferredSelectionToApply(
        deferredSelection = 2 to 2,
        deferredSelectionValue = "한글",
        currentText = "한글 입력",
        applyDeferredSelection = true,
      ),
    )
    // Clean finishComposingText with unchanged text applies the deferred selection.
    assertEquals(
      2 to 2,
      resolveDeferredSelectionToApply(
        deferredSelection = 2 to 2,
        deferredSelectionValue = "한글",
        currentText = "한글",
        applyDeferredSelection = true,
      ),
    )
  }

  @Test
  fun finishComposingTextInvokesComposingFinishedListener() {
    val editor = SelectionAwareEditText(RuntimeEnvironment.getApplication()).apply {
      setText("한글")
    }
    var finishedCount = 0
    editor.composingFinishedListener = { finishedCount += 1 }
    val connection = requireNotNull(editor.onCreateInputConnection(android.view.inputmethod.EditorInfo()))
    connection.finishComposingText()
    assertEquals(1, finishedCount)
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
