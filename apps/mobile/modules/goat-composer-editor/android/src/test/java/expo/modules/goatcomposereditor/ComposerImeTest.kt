package expo.modules.goatcomposereditor

import android.content.res.Configuration
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.util.DisplayMetrics
import android.util.TypedValue
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import expo.modules.kotlin.AppContext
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
      // GoatComposerEditorView adds the editor with these params; TextView reads them when text
      // changes after a layout pass, and a detached view without them throws there.
      layoutParams = ViewGroup.LayoutParams(
        ViewGroup.LayoutParams.MATCH_PARENT,
        ViewGroup.LayoutParams.MATCH_PARENT,
      )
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

  private fun editorWithChip(text: String, chipStart: Int, chipEnd: Int): SelectionAwareEditText {
    val context = RuntimeEnvironment.getApplication()
    return SelectionAwareEditText(context).apply {
      layoutParams = ViewGroup.LayoutParams(
        ViewGroup.LayoutParams.MATCH_PARENT,
        ViewGroup.LayoutParams.WRAP_CONTENT,
      )
      setText(text)
      val source = text.substring(chipStart, chipEnd)
      val token = ComposerToken(
        type = "context",
        source = source,
        label = "file.ts",
        detail = "",
        accent = "",
        iconUri = "",
        tintsIcon = false,
        start = chipStart,
        end = chipEnd,
      )
      val chip = GoatContextChip(
        content = GoatContextChip.Content(label = "file.ts"),
        fontSize = 16f,
        color = android.graphics.Color.BLACK,
        maximumWidth = 400f,
        density = 1f,
      )
      this.text?.setSpan(
        ComposerChipSpan(chip, token),
        chipStart,
        chipEnd,
        Spanned.SPAN_EXCLUSIVE_EXCLUSIVE,
      )
    }
  }

  @Test
  fun multiCharDeleteSurroundingTextDeletesWholeOverlappingChipWithoutSlicing() {
    val editor = editorWithChip("hi @ctx(abc) ok", chipStart = 3, chipEnd = 12)
    editor.setSelection(15)
    val connection = requireNotNull(editor.onCreateInputConnection(EditorInfo()))

    // Multi-char backspace from end crosses into "@ctx(abc)" (indices 10..15).
    assertTrue(connection.deleteSurroundingText(5, 0))
    assertEquals("hi ", editor.text.toString())
    assertEquals(3, editor.selectionStart)

    // Multi-char forward delete crosses into "@ctx(abc)".
    val forwardEditor = editorWithChip("hi @ctx(abc) ok", chipStart = 3, chipEnd = 12)
    forwardEditor.setSelection(1)
    val forwardConnection = requireNotNull(forwardEditor.onCreateInputConnection(EditorInfo()))
    assertTrue(forwardConnection.deleteSurroundingText(0, 4))
    assertEquals("h ok", forwardEditor.text.toString())
    assertEquals(1, forwardEditor.selectionStart)
  }

  @Test
  fun deleteSurroundingTextInCodePointsRespectsEmojiNextToChip() {
    val editor = editorWithChip("@ctx(abc)😀", chipStart = 0, chipEnd = 9)
    editor.setSelection(11)
    val connection = requireNotNull(editor.onCreateInputConnection(EditorInfo()))

    // Deleting 1 code point deletes only the emoji without touching the chip.
    assertTrue(connection.deleteSurroundingTextInCodePoints(1, 0))
    assertEquals("@ctx(abc)", editor.text.toString())
    assertEquals(1, editor.text?.getSpans(0, editor.length(), ComposerChipSpan::class.java)?.size)

    // Deleting 2 code points across emoji + chip deletes both cleanly without slicing.
    val bothEditor = editorWithChip("x @ctx(abc)😀", chipStart = 2, chipEnd = 11)
    bothEditor.setSelection(13)
    val bothConnection = requireNotNull(bothEditor.onCreateInputConnection(EditorInfo()))
    assertTrue(bothConnection.deleteSurroundingTextInCodePoints(2, 0))
    assertEquals("x ", bothEditor.text.toString())
  }

  @Test
  fun deleteSurroundingTextPreservesActiveSelectionOverlappingChipWhileHardwareDelDeletesIt() {
    // Active selection starting inside a chip: deleteSurroundingText must preserve the selection
    // and never slice the straddling chip.
    val straddlingEditor = editorWithChip("hi @ctx(abc) world", chipStart = 3, chipEnd = 12)
    straddlingEditor.setSelection(5, 14) // spans inside chip through " w"
    val straddlingConn = requireNotNull(straddlingEditor.onCreateInputConnection(EditorInfo()))

    assertTrue(straddlingConn.deleteSurroundingText(1, 0))
    assertEquals("hi @ctx(abc) world", straddlingEditor.text.toString())
    assertEquals(5, straddlingEditor.selectionStart)
    assertEquals(14, straddlingEditor.selectionEnd)

    // Deleting further before a straddling chip removes only text outside the chip & selection.
    assertTrue(straddlingConn.deleteSurroundingText(3, 0))
    assertEquals("hi@ctx(abc) world", straddlingEditor.text.toString())
    assertEquals(4, straddlingEditor.selectionStart)
    assertEquals(13, straddlingEditor.selectionEnd)

    // Active selection covering a whole chip preserves the chip & selection while deleting
    // surrounding characters before/after in both char and code-point variants.
    val wholeChipEditor = editorWithChip("😀 @ctx(abc) ok", chipStart = 3, chipEnd = 12)
    wholeChipEditor.setSelection(3, 12)
    val wholeChipConn = requireNotNull(wholeChipEditor.onCreateInputConnection(EditorInfo()))
    assertTrue(wholeChipConn.deleteSurroundingTextInCodePoints(1, 1))
    assertEquals("😀@ctx(abc)ok", wholeChipEditor.text.toString())
    assertEquals(2, wholeChipEditor.selectionStart)
    assertEquals(11, wholeChipEditor.selectionEnd)

    // Active selection preserving a chip while deleting an adjacent chip in code points.
    val twoChipEditor = editorWithChip("@ctx(one) 😀hello", chipStart = 0, chipEnd = 9)
    twoChipEditor.setSelection(12, 17) // "hello"
    val twoChipConn = requireNotNull(twoChipEditor.onCreateInputConnection(EditorInfo()))
    assertTrue(twoChipConn.deleteSurroundingTextInCodePoints(3, 0))
    assertEquals("hello", twoChipEditor.text.toString())
    assertEquals(0, twoChipEditor.selectionStart)
    assertEquals(5, twoChipEditor.selectionEnd)

    // Hardware KEYCODE_DEL with active selection overlapping a chip still deletes the whole chip.
    val delEditor = editorWithChip("hi @ctx(abc) world", chipStart = 3, chipEnd = 12)
    delEditor.setSelection(5, 12)
    assertTrue(
      delEditor.onKeyDown(
        KeyEvent.KEYCODE_DEL,
        KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL),
      ),
    )
    assertEquals("hi  world", delEditor.text.toString())
    assertEquals(3, delEditor.selectionStart)

    // Selection outside chip preserves selection while deleting overlapping chip before it.
    val outsideEditor = editorWithChip("@ctx(abc) hello", chipStart = 0, chipEnd = 9)
    outsideEditor.setSelection(10, 15)
    val outsideConn = requireNotNull(outsideEditor.onCreateInputConnection(EditorInfo()))
    assertTrue(outsideConn.deleteSurroundingText(2, 0))
    assertEquals("hello", outsideEditor.text.toString())
    assertEquals(0, outsideEditor.selectionStart)
    assertEquals(5, outsideEditor.selectionEnd)
  }

  private fun unsafeAppContext(): AppContext {
    val unsafeClass = Class.forName("sun.misc.Unsafe")
    val theUnsafe = unsafeClass.getDeclaredField("theUnsafe").apply { isAccessible = true }.get(null)
    return unsafeClass.getMethod("allocateInstance", Class::class.java)
      .invoke(theUnsafe, AppContext::class.java) as AppContext
  }

  private fun composerEditor(): SelectionAwareEditText {
    // GoatComposerEditorView needs a ReactContext; set the editor up the way its init does.
    val editor = SelectionAwareEditText(RuntimeEnvironment.getApplication())
    val gutter = composerCaretGutterPx(editor.resources.displayMetrics.density)
    return editor.apply {
      // TextView reads its layout params when text changes after a layout pass.
      layoutParams = ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT)
      textSize = 16f
      includeFontPadding = false
      applyComposerLineBreaking(this)
      setPadding(gutter, 0, gutter, 0)
    }
  }

  private fun SelectionAwareEditText.layOut(width: Int) {
    measure(
      View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
      View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED),
    )
    layout(0, 0, width, measuredHeight)
  }

  @Test
  fun cursorAfterAFullHangulLineStaysInsideTheEditor() {
    val editor = composerEditor()
    val line = "가나다라마바사아자차카타파하"
    editor.setText(line)
    editor.layOut(4000)
    // The editor is exactly as wide as the typed line, so the line ends on the border.
    val width = kotlin.math.ceil(editor.layout.getLineMax(0)).toInt() +
      editor.totalPaddingLeft + editor.totalPaddingRight
    editor.layOut(width)
    assertEquals(1, editor.layout.lineCount)

    val cursorX = editor.totalPaddingLeft + editor.layout.getPrimaryHorizontal(line.length)
    val cursorWidth = 2f * editor.resources.displayMetrics.density
    assertTrue("cursor at $cursorX is clipped by a $width px editor", cursorX + cursorWidth <= width)
  }

  @Test
  fun hangulWrapsBySyllableAndTheHeightGrowsWhileComposing() {
    val editor = composerEditor()
    editor.setText("가 " + "나".repeat(40))
    editor.layOut(300)
    // A long word fills the first line instead of moving to the next one whole.
    assertTrue(editor.layout.getLineEnd(0) > 2)

    editor.setText("가")
    editor.layOut(300)
    val oneLine = requireNotNull(resolveLaidOutContentSize(editor.layout)).second
    val editable = editor.text!!
    BaseInputConnection.setComposingSpans(editable)
    editable.append("나".repeat(40))
    editor.layOut(300)
    assertTrue(hasActiveComposingSpan(editable))
    assertTrue(requireNotNull(resolveLaidOutContentSize(editor.layout)).second > oneLine)
  }

  @Test
  fun lineHeightUsesSpAndUpdatesWithContentInsetOnConfigurationChanged() {
    val context = RuntimeEnvironment.getApplication()
    val appContext = unsafeAppContext()
    val metrics = DisplayMetrics().apply {
      setTo(context.resources.displayMetrics)
      density = 2f
      scaledDensity = 2f
    }
    val config = Configuration(context.resources.configuration).apply {
      fontScale = 1f
      densityDpi = 320
    }
    @Suppress("DEPRECATION")
    context.resources.updateConfiguration(config, metrics)

    val view = GoatComposerEditorView(context, appContext)
    val editText = view.getChildAt(0) as SelectionAwareEditText
    view.setFontSize(16f)
    view.setLineHeight(24f)
    view.setContentInsetVertical(6)

    val desiredField = GoatComposerEditorView::class.java
      .getDeclaredField("desiredLineHeightPx")
      .apply { isAccessible = true }
    assertEquals(
      TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 24f, context.resources.displayMetrics).toInt(),
      desiredField.getInt(view),
    )
    assertEquals(12, editText.paddingTop)
    assertEquals(12, editText.paddingBottom)

    val nextMetrics = DisplayMetrics().apply {
      setTo(context.resources.displayMetrics)
      density = 3f
      scaledDensity = 4.5f
    }
    val nextConfig = Configuration(context.resources.configuration).apply {
      fontScale = 1.5f
      densityDpi = 480
    }
    @Suppress("DEPRECATION")
    context.resources.updateConfiguration(nextConfig, nextMetrics)
    view.dispatchConfigurationChanged(nextConfig)

    assertEquals(
      TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 24f, context.resources.displayMetrics).toInt(),
      desiredField.getInt(view),
    )
    assertEquals(18, editText.paddingTop)
    assertEquals(18, editText.paddingBottom)
  }
}
