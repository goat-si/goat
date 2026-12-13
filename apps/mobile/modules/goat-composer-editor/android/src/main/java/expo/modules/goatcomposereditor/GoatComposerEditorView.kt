package expo.modules.goatcomposereditor

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Typeface
import android.os.Build
import android.text.Editable
import android.text.InputType
import android.text.InputFilter
import android.text.Layout
import android.text.Spanned
import android.text.TextUtils
import android.text.TextWatcher
import android.text.style.ReplacementSpan
import android.util.TypedValue
import android.view.DragEvent
import android.view.Gravity
import android.view.GestureDetector
import android.view.MotionEvent
import android.view.KeyEvent
import android.view.ViewGroup
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputConnectionWrapper
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView
import org.json.JSONObject
import kotlin.math.max

class GoatComposerEditorView(context: Context, appContext: AppContext) : ExpoView(
  context,
  appContext
) {
  // React Native ignores the editor's requestLayout(), which makes TextView defer caret scrolls.
  override val shouldUseAndroidLayout = true

  private val editor = SelectionAwareEditText(context) { appContext.currentActivity }
  private val defaultHighlightColor = editor.highlightColor
  private val defaultSelectionColor = context.resolveThemeColor(
    android.R.attr.colorAccent,
    editor.currentTextColor,
  )
  private val onComposerChange by EventDispatcher()
  private val onComposerSelectionChange by EventDispatcher()
  private val onComposerFocus by EventDispatcher()
  private val onComposerBlur by EventDispatcher()
  private val onComposerPasteImages by EventDispatcher()
  private val onComposerContextPress by EventDispatcher()
  private val onComposerPasteContext by EventDispatcher()
  private val onComposerPasteText by EventDispatcher()
  private val onComposerContentSizeChange by EventDispatcher()
  private var applyingNativeValue = false
  private var lastEmittedValue = ""
  private var hasDeferredTokenSpanUpdate = false
  private var deferredSelection: Pair<Int, Int>? = null
  private var deferredSelectionValue: String? = null
  private var pendingContentSizeEmit = false
  private var fontSizeSp: Float? = null
  private var lineHeightSp: Float? = null
  private var desiredLineHeightPx = 0
  private var lastContentHeight = 0
  private var lastContentWidth = 0
  private var lastContentDensity = 0f
  private var contentInsetVerticalDp = 0
  private var contentInsetVertical = 0
  private var tokensJson = "[]"
  private var tokens: List<ComposerToken> = emptyList()
  private val redrawChipsWithIcon: (String) -> Unit = { uri ->
    if (hasComposingText()) {
      hasDeferredTokenSpanUpdate = true
    } else {
      editor.text?.let { editable ->
        editable.getSpans(0, editable.length, ComposerChipSpan::class.java)
          .filter { it.iconUri == uri }
          .forEach {
            editable.setSpan(
              it,
              editable.getSpanStart(it),
              editable.getSpanEnd(it),
              editable.getSpanFlags(it)
            )
          }
      }
    }
  }
  private var autoCorrect = true
  private var spellCheck = true
  private var nativeEventCount = 0
  /** The owner's last replacement this view applied; every edit event reports it. */
  private var lastAppliedReplaceRevision = 0

  init {
    editor.setBackgroundColor(Color.TRANSPARENT)
    editor.gravity = Gravity.TOP or Gravity.START
    editor.includeFontPadding = false
    editor.isSingleLine = false
    editor.minLines = 1
    editor.inputType =
      InputType.TYPE_CLASS_TEXT or
      InputType.TYPE_TEXT_FLAG_MULTI_LINE or
      InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
    editor.setTextColor(Color.BLACK)
    editor.setHintTextColor(Color.GRAY)
    applyComposerLineBreaking(editor)
    editor.setPadding(caretGutterPx(), 0, caretGutterPx(), 0)
    editor.filters = arrayOf(
      InputFilter { _, _, _, dest, start, end ->
        if (editor.readOnly && !applyingNativeValue) dest.subSequence(start, end) else null
      }
    )
    editor.selectionListener = { start, end ->
      if (!applyingNativeValue) {
        val pureSelectionChange =
          shouldEmitPureSelectionChange(editor.text.toString(), lastEmittedValue)
        if (pureSelectionChange) {
          // A user-driven cursor or selection move supersedes any earlier JS-deferred selection.
          deferredSelection = null
          deferredSelectionValue = null
        }
        if (!hasComposingText()) {
          flushDeferredImeUpdates(applyDeferredSelection = !pureSelectionChange)
        }
        // Android updates selection before afterTextChanged runs during text edits;
        // let afterTextChanged emit text and selection in one atomic revision.
        if (pureSelectionChange) {
          emitSelectionChange(start, end)
        }
      }
    }
    editor.composingFinishedListener = {
      if (!applyingNativeValue && !hasComposingText()) {
        flushDeferredImeUpdates(applyDeferredSelection = true)
      }
    }
    editor.pasteImagesListener = { uris ->
      onComposerPasteImages(mapOf("uris" to uris))
    }
    editor.pasteContextListener = { payload ->
      nativeEventCount += 1
      onComposerPasteContext(
        payload + mapOf(
          "value" to editor.text.toString(),
          "eventCount" to nativeEventCount,
          "replaceRevision" to lastAppliedReplaceRevision,
          "selection" to currentSelectionPayload(),
        )
      )
    }
    val contextGestures =
      GestureDetector(
        context,
        object : GestureDetector.SimpleOnGestureListener() {
          override fun onDown(event: MotionEvent) = true
          override fun onSingleTapUp(event: MotionEvent): Boolean {
            val offset = editor.getOffsetForPosition(event.x, event.y)
            val token =
              tokens.firstOrNull {
                (it.type == "context" || it.type == "mention" || it.type == "skill") &&
                  offset in it.start..it.end &&
                  it.end <= editor.length() &&
                  chipContains(it, event.x, event.y)
              }
                ?: return false
            if (token.end <= editor.length() &&
              editor.text.substring(token.start, token.end) == token.source
            ) {
              onComposerContextPress(
                mapOf(
                  "source" to token.source,
                  "start" to token.start,
                  "end" to token.end
                )
              )
            }
            return false
          }
        }
      )
    editor.setOnTouchListener { _, event ->
      contextGestures.onTouchEvent(event)
      false
    }
    editor.pasteTextListener = { text, start, end ->
      nativeEventCount += 1
      onComposerPasteText(
        mapOf(
          "value" to editor.text.toString(),
          "eventCount" to nativeEventCount,
          "replaceRevision" to lastAppliedReplaceRevision,
          "text" to text,
          "selection" to currentSelectionPayload(start, end),
        ),
      )
    }
    editor.setOnFocusChangeListener { _, hasFocus ->
      if (hasFocus) {
        onComposerFocus(emptyMap<String, Any>())
      } else {
        onComposerBlur(emptyMap<String, Any>())
      }
    }
    editor.addTextChangedListener(
      object : TextWatcher {
        override fun beforeTextChanged(
          text: CharSequence?,
          start: Int,
          count: Int,
          after: Int
        ) = Unit
        override fun onTextChanged(text: CharSequence?, start: Int, before: Int, count: Int) = Unit

        override fun afterTextChanged(editable: Editable?) {
          if (applyingNativeValue) return
          val nextValue = editable.toString()
          lastEmittedValue = nextValue
          // Any user/IME text mutation supersedes earlier deferred JS selection requests.
          deferredSelection = null
          deferredSelectionValue = null
          if (!hasComposingText()) {
            flushDeferredImeUpdates(applyDeferredSelection = false)
          }
          val selection = currentSelectionPayload()
          nativeEventCount += 1
          onComposerChange(
            mapOf(
              "value" to nextValue,
              "selection" to selection,
              "eventCount" to nativeEventCount,
              "replaceRevision" to lastAppliedReplaceRevision,
            ),
          )
          scheduleContentSizeEmit()
        }
      },
    )
    editor.addOnLayoutChangeListener { _, left, _, right, _, oldLeft, _, oldRight, _ ->
      if (right - left != oldRight - oldLeft) {
        if (hasComposingText()) {
          hasDeferredTokenSpanUpdate = true
        } else {
          applyTokenSpans(force = true)
        }
      }
      emitContentSizeIfNeeded()
    }
    addView(
      editor,
      LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT),
    )
  }

  @Suppress("ReturnCount")
  fun setControlledDocumentJson(documentJson: String) {
    val document = try {
      JSONObject(documentJson)
    } catch (_: Exception) {
      return
    }
    val currentText = editor.text.toString()
    val documentValue = document.optString("value")
    val replaceRevision = document.optInt("replaceRevision", lastAppliedReplaceRevision)
    val replacing = replaceRevision != lastAppliedReplaceRevision
    if (
      !shouldApplyControlledDocument(
        replacing = replacing,
        mostRecentEventCount = document.optInt("mostRecentEventCount", -1),
        nativeEventCount = nativeEventCount,
        isNativeEcho = document.optBoolean("isNativeEcho"),
        echoMatchesText = currentText == documentValue,
      )
    ) {
      return
    }
    lastAppliedReplaceRevision = replaceRevision
    // Typing appended after the text JS last saw (it never saw these keystrokes) survives a Send clear.
    val keptTyping =
      if (replacing && document.has("replaceBase") && !document.isNull("replaceBase")) {
        typingAfterReplaceBase(document.optString("replaceBase"), currentText)
      } else {
        null
      }
    val value = documentValue + (keptTyping ?: "")

    val nextTokensJson = document.optString("tokensJson", "[]")
    val nextTokens = if (nextTokensJson == tokensJson) tokens else parseTokens(nextTokensJson)
    val requestedSelection =
      if (keptTyping != null) {
        JSONObject(mapOf("start" to value.length, "end" to value.length))
      } else {
        document.optJSONObject("selection")
      }
    val previousSelectionStart = editor.selectionStart.coerceAtLeast(0)
    val previousSelectionEnd = editor.selectionEnd.coerceAtLeast(0)
    val valueChanged = currentText != value
    val composing = hasComposingText()

    applyingNativeValue = true
    try {
      tokensJson = nextTokensJson
      tokens = nextTokens
      if (valueChanged) {
        hasDeferredTokenSpanUpdate = false
        deferredSelection = null
        deferredSelectionValue = null
        clearComposingSpansForControlledReset(editor.text)
        editor.setText(value)
        lastEmittedValue = value
        // A replacement (Send) also resets the keyboard, so its next keystroke cannot join a
        // syllable or prediction from the sent text.
        if (composing || replacing) {
          val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
          imm?.restartInput(editor)
        }
        applyTokenSpans(force = true)
        if (requestedSelection != null) {
          applySelection(
            requestedSelection.optInt("start", previousSelectionStart),
            requestedSelection.optInt("end", previousSelectionEnd),
          )
        } else {
          applySelection(previousSelectionStart, previousSelectionEnd)
        }
      } else if (composing) {
        val editable = editor.text
        if (editable != null && !chipsMatchCurrentTokens(editable)) {
          hasDeferredTokenSpanUpdate = true
        }
        if (requestedSelection != null && !document.optBoolean("isNativeEcho")) {
          deferredSelection =
            requestedSelection.optInt("start", previousSelectionStart) to
              requestedSelection.optInt("end", previousSelectionEnd)
          deferredSelectionValue = value
        }
      } else {
        applyTokenSpans(force = false)
        if (requestedSelection != null) {
          applySelection(
            requestedSelection.optInt("start", previousSelectionStart),
            requestedSelection.optInt("end", previousSelectionEnd),
          )
        }
      }
    } finally {
      applyingNativeValue = false
    }
    if (keptTyping != null) {
      // JS dropped the events that carried this typing (they predate the replacement); report it again.
      nativeEventCount += 1
      onComposerChange(
        mapOf(
          "value" to editor.text.toString(),
          "selection" to currentSelectionPayload(),
          "eventCount" to nativeEventCount,
          "replaceRevision" to lastAppliedReplaceRevision,
        ),
      )
    }
    scheduleContentSizeEmit()
  }

  fun setThemeJson(themeJson: String) {
    try {
      val theme = JSONObject(themeJson)
      editor.setTextColor(parseColor(theme.optString("text"), Color.BLACK))
      editor.setHintTextColor(parseColor(theme.optString("placeholder"), Color.GRAY))
      if (theme.isNull("selection")) {
        resetSelectionTheme()
      } else {
        applySelectionTheme(parseColor(theme.optString("selection"), editor.currentTextColor))
      }
      if (hasComposingText()) {
        hasDeferredTokenSpanUpdate = true
      } else {
        applyTokenSpans(force = true)
      }
    } catch (_: Exception) {
    }
  }

  fun setPlaceholder(placeholder: String) {
    editor.placeholder = placeholder
  }

  fun setClipboardFragment(fragment: String) {
    editor.clipboardFragment = fragment
  }

  fun setFontFamily(fontFamily: String) {
    editor.typeface = if (fontFamily.contains("Mono", ignoreCase = true)) {
      Typeface.MONOSPACE
    } else {
      Typeface.DEFAULT
    }
    editor.applyPlaceholder()
  }

  fun setFontSize(fontSize: Float) {
    fontSizeSp = fontSize
    editor.textSize = fontSize
    applyLineHeight()
    if (hasComposingText()) {
      hasDeferredTokenSpanUpdate = true
    } else {
      applyTokenSpans(force = true)
    }
    editor.applyPlaceholder()
  }

  fun setLineHeight(lineHeight: Float) {
    lineHeightSp = lineHeight
    updateLineHeightFromSp()
  }

  fun setSingleLineCentered(centered: Boolean) {
    editor.gravity = if (centered) {
      Gravity.CENTER_VERTICAL or Gravity.START
    } else {
      Gravity.TOP or Gravity.START
    }
  }

  fun setContentInsetVertical(contentInsetVertical: Int) {
    contentInsetVerticalDp = max(0, contentInsetVertical)
    applyContentInsetVertical()
    emitContentSizeIfNeeded()
  }

  override fun onConfigurationChanged(newConfig: Configuration) {
    super.onConfigurationChanged(newConfig)
    fontSizeSp?.let { editor.textSize = it }
    updateLineHeightFromSp()
    applyContentInsetVertical()
    if (hasComposingText()) {
      hasDeferredTokenSpanUpdate = true
    } else {
      applyTokenSpans(force = true)
    }
    editor.applyPlaceholder()
    emitContentSizeIfNeeded()
  }

  fun setEditable(editable: Boolean) {
    editor.isEnabled = editable
    editor.isFocusable = editable
    editor.isFocusableInTouchMode = editable
    editor.isCursorVisible = editable && !editor.readOnly
  }

  fun setReadOnly(readOnly: Boolean) {
    editor.readOnly = readOnly
    editor.isCursorVisible = editor.isEnabled && !readOnly
  }

  fun setScrollEnabled(scrollEnabled: Boolean) {
    editor.isVerticalScrollBarEnabled = scrollEnabled
  }

  fun setAutoFocus(autoFocus: Boolean) {
    if (autoFocus) {
      post { focusEditor() }
    }
  }

  fun setAutoCorrect(autoCorrect: Boolean) {
    this.autoCorrect = autoCorrect
    updateInputFlags()
  }

  fun setSpellCheck(spellCheck: Boolean) {
    this.spellCheck = spellCheck
    updateInputFlags()
  }

  fun setTextPasteThresholdBytes(threshold: Int) {
    editor.textPasteThresholdBytes = threshold
  }

  fun setTextPasteThresholdLines(threshold: Int) {
    editor.textPasteThresholdLines = threshold
  }

  fun setMaxInputChars(maxInputChars: Int) {
    editor.maxInputChars = maxInputChars
  }

  fun focusEditor() {
    editor.requestFocus()
    val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
    if (!editor.hasWindowFocus() || imm?.showSoftInput(editor, InputMethodManager.SHOW_IMPLICIT) != true) {
      editor.post {
        if (editor.isFocused) {
          imm?.showSoftInput(editor, InputMethodManager.SHOW_IMPLICIT)
        }
      }
    }
  }

  fun blurEditor() {
    // The IME belongs to the window: leave it alone when another text field holds focus.
    val focused = editor.rootView.findFocus()
    if (focused != null && focused !== editor && focused.onCheckIsTextEditor()) return
    editor.clearFocus()
    val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
    imm?.hideSoftInputFromWindow(editor.windowToken, 0)
  }

  fun setSelection(start: Int, end: Int) {
    val previous = applyingNativeValue
    applyingNativeValue = true
    try {
      applySelection(start, end)
    } finally {
      applyingNativeValue = previous
    }
  }

  private fun applySelection(start: Int, end: Int) {
    val textLength = editor.text?.length ?: 0
    val safeStart = start.coerceIn(0, textLength)
    val safeEnd = end.coerceIn(0, textLength)
    // Re-applying an unchanged selection resets the keyboard's suggestion
    // state, so a no-op assignment must be skipped.
    if (editor.selectionStart == safeStart && editor.selectionEnd == safeEnd) return
    editor.setSelection(safeStart, safeEnd)
  }

  private fun updateInputFlags() {
    var flags =
      InputType.TYPE_CLASS_TEXT or
        InputType.TYPE_TEXT_FLAG_MULTI_LINE or
        InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
    flags = if (autoCorrect && spellCheck) {
      flags or InputType.TYPE_TEXT_FLAG_AUTO_CORRECT
    } else {
      flags or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
    }
    if (editor.inputType != flags) {
      editor.inputType = flags
    }
  }

  private fun updateLineHeightFromSp() {
    val sp = lineHeightSp ?: return
    desiredLineHeightPx = TypedValue.applyDimension(
      TypedValue.COMPLEX_UNIT_SP,
      sp,
      resources.displayMetrics,
    ).toInt()
    applyLineHeight()
  }

  private fun applyContentInsetVertical() {
    contentInsetVertical =
      max(0, (contentInsetVerticalDp * resources.displayMetrics.density).toInt())
    editor.setPadding(caretGutterPx(), contentInsetVertical, caretGutterPx(), contentInsetVertical)
  }

  private fun caretGutterPx(): Int = composerCaretGutterPx(resources.displayMetrics.density)

  private fun applyLineHeight() {
    if (desiredLineHeightPx <= 0) return
    val fontHeight = editor.paint.fontMetricsInt.descent - editor.paint.fontMetricsInt.ascent
    editor.setLineSpacing(max(0, desiredLineHeightPx - fontHeight).toFloat(), 1f)
  }

  private fun applySelectionTheme(color: Int) {
    editor.highlightColor = color.withAlpha(0x52)
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return

    editor.textCursorDrawable = editor.textCursorDrawable?.mutate()?.apply { setTint(color) }
    editor.textSelectHandle?.mutate()?.setTint(color)
    editor.textSelectHandleLeft?.mutate()?.setTint(color)
    editor.textSelectHandleRight?.mutate()?.setTint(color)
  }

  private fun resetSelectionTheme() {
    applySelectionTheme(defaultSelectionColor)
    editor.highlightColor = defaultHighlightColor
  }

  private fun currentSelectionPayload(
    start: Int = editor.selectionStart,
    end: Int = editor.selectionEnd
  ): Map<String, Int> =
    mapOf(
      "start" to minOf(start, end).coerceAtLeast(0),
      "end" to maxOf(start, end).coerceAtLeast(0),
    )

  private fun emitSelectionChange(start: Int, end: Int) {
    // Caret moves advance the revision counter like text edits do: a
    // controlled payload computed before this move is stale and must fail the
    // revision guard instead of yanking the caret back mid-typing.
    nativeEventCount += 1
    onComposerSelectionChange(
      mapOf(
        "value" to editor.text.toString(),
        "selection" to currentSelectionPayload(start, end),
        "eventCount" to nativeEventCount,
        "replaceRevision" to lastAppliedReplaceRevision,
      ),
    )
  }

  private fun scheduleContentSizeEmit() {
    emitContentSizeIfNeeded()
    if (pendingContentSizeEmit) return
    pendingContentSizeEmit = true
    editor.post {
      pendingContentSizeEmit = false
      emitContentSizeIfNeeded()
    }
  }

  private fun emitContentSizeIfNeeded() {
    // Wait for Android's laid-out text instead of falling back to measuredHeight
    // (which includes vertical insets and equals the 36dp minimum, prematurely expanding 1-line drafts).
    val (contentWidth, contentHeight) = resolveLaidOutContentSize(editor.layout) ?: return
    val density = resources.displayMetrics.density
    if (
      contentHeight == lastContentHeight &&
      contentWidth == lastContentWidth &&
      density == lastContentDensity
    ) {
      return
    }
    lastContentHeight = contentHeight
    lastContentWidth = contentWidth
    lastContentDensity = density
    onComposerContentSizeChange(
      mapOf("width" to contentWidth / density, "height" to contentHeight / density),
    )
  }

  // A chip is one replacement span, so a tap on its right half reports the offset at its end,
  // and a tap below the last line clamps to it; only the chip's drawn bounds count.
  private fun chipContains(token: ComposerToken, viewX: Float, viewY: Float): Boolean {
    val layout = editor.layout ?: return false
    val x = viewX - editor.totalPaddingLeft + editor.scrollX
    val y = viewY - editor.totalPaddingTop + editor.scrollY
    val line = layout.getLineForOffset(token.start)
    val left = layout.getPrimaryHorizontal(token.start)
    val right =
      if (layout.getLineForOffset(token.end) == line) {
        layout.getPrimaryHorizontal(token.end)
      } else {
        layout.getLineRight(line)
      }
    return y >= layout.getLineTop(line) && y <= layout.getLineBottom(line) &&
      x >= minOf(left, right) && x <= maxOf(left, right)
  }

  private fun hasComposingText(): Boolean = hasActiveComposingSpan(editor.text)

  private fun flushDeferredImeUpdates(applyDeferredSelection: Boolean = true) {
    if (applyingNativeValue || hasComposingText()) return
    val needsSpans = hasDeferredTokenSpanUpdate
    val pendingSel = resolveDeferredSelectionToApply(
      deferredSelection = deferredSelection,
      deferredSelectionValue = deferredSelectionValue,
      currentText = editor.text.toString(),
      applyDeferredSelection = applyDeferredSelection,
    )
    if (!needsSpans && pendingSel == null) {
      deferredSelection = null
      deferredSelectionValue = null
      return
    }
    applyingNativeValue = true
    try {
      if (needsSpans) {
        hasDeferredTokenSpanUpdate = false
        applyTokenSpans(force = true)
      }
      if (pendingSel != null) {
        deferredSelection = null
        deferredSelectionValue = null
        applySelection(pendingSel.first, pendingSel.second)
      }
    } finally {
      applyingNativeValue = false
    }
  }

  private fun chipsMatchCurrentTokens(editable: Editable): Boolean {
    val expected = tokens.filter { token ->
      token.start >= 0 &&
        token.end > token.start &&
        token.end <= editable.length &&
        editable.substring(token.start, token.end) == token.source
    }
    val existing = editable.getSpans(0, editable.length, ComposerChipSpan::class.java)
      .sortedBy { editable.getSpanStart(it) }
    if (existing.size != expected.size) return false
    return existing.indices.all { index ->
      val span = existing[index]
      val token = expected[index]
      editable.getSpanStart(span) == token.start &&
        editable.getSpanEnd(span) == token.end &&
        span.token == token
    }
  }

  private fun applyTokenSpans(force: Boolean = true) {
    val editable = editor.text ?: return
    if (!force && chipsMatchCurrentTokens(editable)) return
    editable.getSpans(
      0,
      editable.length,
      ComposerChipSpan::class.java
    ).forEach(editable::removeSpan)
    tokens.forEach { token ->
      if (token.start < 0 || token.end <= token.start || token.end > editable.length) return@forEach
      val expectedSource = editable.substring(token.start, token.end)
      if (expectedSource != token.source) return@forEach
      GoatChipIcons.load(context, token.iconUri, redrawChipsWithIcon)
      editable.setSpan(
        ComposerChipSpan(
          GoatContextChip(
            content = GoatContextChip.Content(
              label = token.label,
              detail = token.detail,
              iconUri = token.iconUri,
              tintsIcon = token.tintsIcon,
              botAvatar = token.botAvatar
            ),
            fontSize = editor.textSize,
            color = GoatContextChip.color(token.accent, editor.currentTextColor),
            maximumWidth = (
              editor.width.takeIf {
                it > 0
              } ?: resources.displayMetrics.widthPixels
              ).toFloat(),
            density = resources.displayMetrics.density,
          ),
          token,
        ),
        token.start,
        token.end,
        Spanned.SPAN_EXCLUSIVE_EXCLUSIVE,
      )
    }
    editor.invalidate()
  }

  private fun parseColor(value: String, fallback: Int): Int =
    try {
      val androidColor = if (value.length == 9 && value.startsWith("#")) {
        "#${value.takeLast(2)}${value.substring(1, 7)}"
      } else {
        value
      }
      Color.parseColor(androidColor)
    } catch (_: Exception) {
      fallback
    }
}

private fun Int.withAlpha(alpha: Int): Int = (this and 0x00FFFFFF) or (alpha shl 24)

internal fun hasActiveComposingSpan(editable: Editable?): Boolean =
  editable != null && BaseInputConnection.getComposingSpanStart(editable) >= 0

internal fun clearComposingSpansForControlledReset(editable: Editable?) {
  editable?.let { BaseInputConnection.removeComposingSpans(it) }
}

/**
 * A payload older than the view's own edits is stale, unless it is the owner's replacement (Send
 * clearing the box): that wins over native events JS has not seen yet, which JS then drops by the
 * replacement revision they report.
 */
internal fun shouldApplyControlledDocument(
  replacing: Boolean,
  mostRecentEventCount: Int,
  nativeEventCount: Int,
  isNativeEcho: Boolean,
  echoMatchesText: Boolean,
): Boolean {
  if (replacing) return true
  if (mostRecentEventCount < nativeEventCount) return false
  return !isNativeEcho || echoMatchesText
}

/** What was typed after [base] (the text JS last saw) while the box still starts with it. */
internal fun typingAfterReplaceBase(base: String, current: String): String? =
  if (current.length > base.length && current.startsWith(base)) current.substring(base.length) else null

internal fun shouldEmitPureSelectionChange(currentText: String, lastEmittedValue: String): Boolean =
  currentText == lastEmittedValue

internal fun resolveDeferredSelectionToApply(
  deferredSelection: Pair<Int, Int>?,
  deferredSelectionValue: String?,
  currentText: String,
  applyDeferredSelection: Boolean,
): Pair<Int, Int>? {
  if (!applyDeferredSelection || deferredSelection == null) return null
  if (deferredSelectionValue != null && deferredSelectionValue != currentText) return null
  return deferredSelection
}

internal fun resolveLaidOutContentSize(layout: android.text.Layout?): Pair<Int, Int>? {
  if (layout == null) return null
  val contentHeight = layout.height
  val contentWidth = if (layout.lineCount == 1) layout.getLineMax(0).toInt() else 0
  return contentWidth to contentHeight
}

/**
 * Room beside the text for the cursor. TextView fudges its clip by the cursor width, but with no
 * padding a line that fills the width (Hangul, kana and Han glyphs are all one em, so they often
 * end flush) still puts the cursor on the view's clipped border.
 */
internal fun composerCaretGutterPx(density: Float): Int = kotlin.math.ceil(2f * density).toInt()

/**
 * CJK wraps by character while typing: high-quality breaking, hyphenation and phrase-based
 * Korean/Japanese breaking reflow earlier text or move whole words as each syllable lands.
 */
internal fun applyComposerLineBreaking(editor: EditText) {
  editor.breakStrategy = Layout.BREAK_STRATEGY_SIMPLE
  editor.hyphenationFrequency = Layout.HYPHENATION_FREQUENCY_NONE
  if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
    editor.lineBreakWordStyle = android.graphics.text.LineBreakConfig.LINE_BREAK_WORD_STYLE_NONE
  }
}

private fun Context.resolveThemeColor(attribute: Int, fallback: Int): Int {
  val value = TypedValue()
  return if (theme.resolveAttribute(attribute, value, true)) value.data else fallback
}

internal data class ComposerToken(
  val type: String,
  val source: String,
  val label: String,
  val detail: String,
  val accent: String,
  val iconUri: String,
  val tintsIcon: Boolean,
  val start: Int,
  val end: Int,
  val botAvatar: GoatContextChip.BotAvatar? = null
)

internal class ComposerChipSpan(
  private val chip: GoatContextChip,
  val token: ComposerToken,
) : ReplacementSpan() {
  val iconUri get() = chip.iconUri

  override fun getSize(
    paint: Paint,
    text: CharSequence,
    start: Int,
    end: Int,
    fontMetrics: Paint.FontMetricsInt?
  ): Int {
    fontMetrics?.let {
      val base = paint.fontMetricsInt
      it.top = base.top
      it.ascent = base.ascent
      it.descent = base.descent
      it.bottom = base.bottom
    }
    // toInt() truncates; a fractional pixel would leave the span narrower than the chip
    // draws and clip its right-hand border.
    return kotlin.math.ceil(chip.width).toInt()
  }

  override fun draw(
    canvas: Canvas,
    text: CharSequence,
    start: Int,
    end: Int,
    x: Float,
    top: Int,
    y: Int,
    bottom: Int,
    paint: Paint
  ) {
    val metrics = paint.fontMetrics
    chip.draw(canvas, x, y + (metrics.ascent + metrics.descent - chip.height) / 2)
  }
}

private fun parseBotAvatar(obj: org.json.JSONObject?): GoatContextChip.BotAvatar? {
  if (obj == null) return null
  val kind = obj.optString("kind")
  if (kind.isEmpty()) return null
  val viewBoxArray = obj.optJSONArray("viewBox")
  val viewBox = if (viewBoxArray != null) {
    List(viewBoxArray.length()) { idx -> viewBoxArray.optDouble(idx, 0.0).toFloat() }
  } else {
    emptyList()
  }
  val bodyPathsArray = obj.optJSONArray("bodyPaths")
  val bodyPaths = if (bodyPathsArray != null) {
    List(bodyPathsArray.length()) { idx -> bodyPathsArray.optString(idx) }.filter { it.isNotEmpty() }
  } else {
    emptyList()
  }
  val ellipsesArray = obj.optJSONArray("bodyEllipses")
  val bodyEllipses = if (ellipsesArray != null) {
    List(ellipsesArray.length()) { idx ->
      val item = ellipsesArray.optJSONObject(idx)
      GoatContextChip.BotAvatarEllipse(
        cx = item?.optDouble("cx", 0.0)?.toFloat() ?: 0f,
        cy = item?.optDouble("cy", 0.0)?.toFloat() ?: 0f,
        rx = item?.optDouble("rx", 0.0)?.toFloat() ?: 0f,
        ry = item?.optDouble("ry", 0.0)?.toFloat() ?: 0f
      )
    }
  } else {
    emptyList()
  }
  val eyesArray = obj.optJSONArray("eyes")
  val eyes = if (eyesArray != null) {
    List(eyesArray.length()) { idx ->
      val item = eyesArray.optJSONObject(idx)
      GoatContextChip.BotAvatarEye(
        cx = item?.optDouble("cx", 0.0)?.toFloat() ?: 0f,
        cy = item?.optDouble("cy", 0.0)?.toFloat() ?: 0f,
        rx = item?.optDouble("rx", 0.0)?.toFloat() ?: 0f,
        ry = item?.optDouble("ry", 0.0)?.toFloat() ?: 0f,
        rotateDeg = item?.optDouble("rotateDeg", 0.0)?.toFloat() ?: 0f
      )
    }
  } else {
    emptyList()
  }
  return GoatContextChip.BotAvatar(
    kind = kind,
    crop = obj.optString("crop", "circle"),
    viewBox = viewBox,
    bodyPaths = bodyPaths,
    bodyEllipses = bodyEllipses,
    eyes = eyes,
    bodyFill = if (obj.isNull("bodyFill")) "" else obj.optString("bodyFill"),
    eyesFill = if (obj.isNull("eyesFill")) "" else obj.optString("eyesFill"),
    glyph = if (obj.isNull("glyph")) "" else obj.optString("glyph"),
    badgeFill = if (obj.isNull("badgeFill")) "" else obj.optString("badgeFill"),
    badgeTextFill = if (obj.isNull("badgeTextFill")) "" else obj.optString("badgeTextFill")
  )
}

private fun parseTokens(value: String): List<ComposerToken> = try {
  val array = org.json.JSONArray(value)
  List(array.length()) { index ->
    val token = array.getJSONObject(index)
    ComposerToken(
      type = token.optString("type"),
      source = token.optString("source"),
      label = token.optString("label"),
      detail = token.optString("detail"),
      accent = token.optString("accent"),
      iconUri = if (token.isNull("iconUri")) "" else token.optString("iconUri"),
      tintsIcon = token.optBoolean("tintsIcon"),
      start = token.optInt("start"),
      end = token.optInt("end"),
      botAvatar = parseBotAvatar(token.optJSONObject("botAvatar")),
    )
  }
} catch (_: Exception) {
  emptyList()
}

internal class SelectionAwareEditText(
  context: Context,
  private val currentActivity: () -> Activity? = { context as? Activity }
) : EditText(context) {
  var readOnly = false
  var selectionListener: ((Int, Int) -> Unit)? = null
  var composingFinishedListener: (() -> Unit)? = null
  var pasteImagesListener: ((List<String>) -> Unit)? = null
  var pasteContextListener: ((Map<String, String>) -> Unit)? = null
  var pasteTextListener: ((String, Int, Int) -> Unit)? = null
  var textPasteThresholdBytes = 0
  var textPasteThresholdLines = 0
  var maxInputChars = Int.MAX_VALUE
  var clipboardFragment = ""

  /**
   * Editable TextView hints do not ellipsize, so long placeholders wrap and grow the composer.
   * Truncate the hint to the measured width instead.
   */
  var placeholder = ""
    set(value) {
      field = value
      applyPlaceholder()
    }

  fun applyPlaceholder(availableWidth: Int = width - compoundPaddingLeft - compoundPaddingRight) {
    val next =
      if (availableWidth > 0) {
        TextUtils.ellipsize(placeholder, paint, availableWidth.toFloat(), TextUtils.TruncateAt.END)
      } else {
        placeholder
      }
    if (hint?.toString() != next.toString()) hint = next
  }

  override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
    if (MeasureSpec.getMode(widthMeasureSpec) != MeasureSpec.UNSPECIFIED) {
      applyPlaceholder(
        MeasureSpec.getSize(widthMeasureSpec) - compoundPaddingLeft - compoundPaddingRight
      )
    }
    super.onMeasure(widthMeasureSpec, heightMeasureSpec)
  }

  private fun overlappingChipSpans(
    content: Editable,
    from: Int,
    to: Int,
  ): List<ComposerChipSpan> {
    if (to <= from) return emptyList()
    return content.getSpans(from, to, ComposerChipSpan::class.java).filter {
      content.getSpanStart(it) < to && content.getSpanEnd(it) > from
    }
  }

  private fun offsetByCodePointsClamped(
    text: CharSequence,
    index: Int,
    codePointOffset: Int,
  ): Int {
    var pos = index.coerceIn(0, text.length)
    if (codePointOffset > 0) {
      var remaining = codePointOffset
      while (remaining > 0 && pos < text.length) {
        pos += Character.charCount(Character.codePointAt(text, pos))
        remaining -= 1
      }
    } else if (codePointOffset < 0) {
      var remaining = -codePointOffset
      while (remaining > 0 && pos > 0) {
        pos -= Character.charCount(Character.codePointBefore(text, pos))
        remaining -= 1
      }
    }
    return pos
  }

  private fun snapSurrogateStart(content: CharSequence, index: Int): Int =
    if (
      index in 1 until content.length &&
      Character.isSurrogatePair(content[index - 1], content[index])
    ) {
      index - 1
    } else {
      index
    }

  private fun snapSurrogateEnd(content: CharSequence, index: Int): Int =
    if (
      index in 1 until content.length &&
      Character.isSurrogatePair(content[index - 1], content[index])
    ) {
      index + 1
    } else {
      index
    }

  private fun deleteChip(backwards: Boolean): Boolean {
    if (readOnly) return false
    val content = text ?: return false
    val start = minOf(selectionStart, selectionEnd)
    val end = maxOf(selectionStart, selectionEnd)
    if (start < 0 || end < 0) return false
    val from = if (start == end && backwards) {
      offsetByCodePointsClamped(content, start, -1)
    } else {
      start
    }
    val to = if (start == end && !backwards) {
      offsetByCodePointsClamped(content, end, 1)
    } else {
      end
    }
    val spans = overlappingChipSpans(content, from, to)
    if (spans.isEmpty()) return false
    val first = snapSurrogateStart(content, minOf(from, spans.minOf { content.getSpanStart(it) }))
    val last = snapSurrogateEnd(content, maxOf(to, spans.maxOf { content.getSpanEnd(it) }))
    beginBatchEdit()
    try {
      content.delete(first, last)
      setSelection(first)
    } finally {
      endBatchEdit()
    }
    return true
  }

  override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
    val handled = when (keyCode) {
      KeyEvent.KEYCODE_DEL -> deleteChip(true)
      KeyEvent.KEYCODE_FORWARD_DEL -> deleteChip(false)
      else -> false
    }
    return handled || super.onKeyDown(keyCode, event)
  }

  private fun deleteAdjacentChip(
    beforeLength: Int,
    afterLength: Int,
    inCodePoints: Boolean = false,
  ): Boolean {
    if (readOnly) return false
    val content = text ?: return false
    val start = minOf(selectionStart, selectionEnd)
    val end = maxOf(selectionStart, selectionEnd)
    if (start < 0 || end < 0) return false
    if (beforeLength <= 0 && afterLength <= 0) return false

    val beforeCount = beforeLength.coerceAtLeast(0)
    val afterCount = afterLength.coerceAtLeast(0)
    val beforeStart = if (beforeCount == 0) {
      start
    } else if (inCodePoints) {
      offsetByCodePointsClamped(content, start, -beforeCount)
    } else {
      (start - beforeCount).coerceAtLeast(0)
    }
    val afterEnd = if (afterCount == 0) {
      end
    } else if (inCodePoints) {
      offsetByCodePointsClamped(content, end, afterCount)
    } else {
      (end + afterCount).coerceAtMost(content.length)
    }

    if (start == end) {
      val spans = overlappingChipSpans(content, beforeStart, afterEnd)
      if (spans.isEmpty()) return false
      val first = snapSurrogateStart(
        content,
        minOf(beforeStart, spans.minOf { content.getSpanStart(it) }),
      )
      val last = snapSurrogateEnd(
        content,
        maxOf(afterEnd, spans.maxOf { content.getSpanEnd(it) }),
      )
      beginBatchEdit()
      try {
        content.delete(first, last)
        setSelection(first)
      } finally {
        endBatchEdit()
      }
      return true
    }

    // InputConnection.deleteSurroundingText* MUST preserve the active selection [start, end)
    // and delete only surrounding text outside it, while never slicing a chip span.
    val beforeSpans = overlappingChipSpans(content, beforeStart, start)
    val afterSpans = overlappingChipSpans(content, end, afterEnd)
    if (beforeSpans.isEmpty() && afterSpans.isEmpty()) return false

    val originalSelectionStart = selectionStart
    val originalSelectionEnd = selectionEnd
    val straddlingBeforeStart = beforeSpans
      .filter { content.getSpanEnd(it) > start }
      .minOfOrNull { content.getSpanStart(it) }
    val beforeDeleteEnd = straddlingBeforeStart ?: start
    val strictBeforeSpans = if (beforeStart < beforeDeleteEnd) {
      overlappingChipSpans(content, beforeStart, beforeDeleteEnd)
    } else {
      emptyList()
    }
    val beforeFirst = if (beforeStart < beforeDeleteEnd) {
      snapSurrogateStart(
        content,
        minOf(
          beforeStart,
          strictBeforeSpans.minOfOrNull { content.getSpanStart(it) } ?: beforeStart,
        ),
      )
    } else {
      beforeDeleteEnd
    }

    val straddlingAfterEnd = afterSpans
      .filter { content.getSpanStart(it) < end }
      .maxOfOrNull { content.getSpanEnd(it) }
    val afterDeleteStart = straddlingAfterEnd ?: end
    val strictAfterSpans = if (afterDeleteStart < afterEnd) {
      overlappingChipSpans(content, afterDeleteStart, afterEnd)
    } else {
      emptyList()
    }
    val afterLast = if (afterDeleteStart < afterEnd) {
      snapSurrogateEnd(
        content,
        maxOf(
          afterEnd,
          strictAfterSpans.maxOfOrNull { content.getSpanEnd(it) } ?: afterEnd,
        ),
      )
    } else {
      afterDeleteStart
    }

    val beforeRemoved = (beforeDeleteEnd - beforeFirst).coerceAtLeast(0)
    beginBatchEdit()
    try {
      if (afterLast > afterDeleteStart) {
        content.delete(afterDeleteStart, afterLast)
      }
      if (beforeRemoved > 0) {
        content.delete(beforeFirst, beforeDeleteEnd)
      }
      setSelection(
        (originalSelectionStart - beforeRemoved).coerceIn(0, content.length),
        (originalSelectionEnd - beforeRemoved).coerceIn(0, content.length),
      )
    } finally {
      endBatchEdit()
    }
    return true
  }

  override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection? {
    val connection = super.onCreateInputConnection(outAttrs) ?: return null
    return object : InputConnectionWrapper(connection, false) {
      override fun deleteSurroundingText(
        beforeLength: Int,
        afterLength: Int
      ): Boolean = deleteAdjacentChip(beforeLength, afterLength, inCodePoints = false) ||
        super.deleteSurroundingText(beforeLength, afterLength)
      override fun deleteSurroundingTextInCodePoints(
        beforeLength: Int,
        afterLength: Int
      ): Boolean = deleteAdjacentChip(beforeLength, afterLength, inCodePoints = true) ||
        super.deleteSurroundingTextInCodePoints(beforeLength, afterLength)
      override fun finishComposingText(): Boolean {
        val result = super.finishComposingText()
        composingFinishedListener?.invoke()
        return result
      }
    }
  }
  override fun onSelectionChanged(selStart: Int, selEnd: Int) {
    super.onSelectionChanged(selStart, selEnd)
    selectionListener?.invoke(selStart, selEnd)
  }

  override fun onDragEvent(event: DragEvent): Boolean = when {
    readOnly || !isEnabled -> false
    event.action == DragEvent.ACTION_DROP && event.clipDescription?.hasMimeType(
      "image/*"
    ) == true ->
      dropImages(event)
    else -> super.onDragEvent(event)
  }

  private fun dropImages(event: DragEvent): Boolean {
    val clip = event.clipData
    val activity = currentActivity()
    val listener = pasteImagesListener
    if (clip == null || activity == null || listener == null) return false
    val imageUris = try {
      // Keep the activity-scoped grant while JavaScript asynchronously reads the dropped images.
      activity.requestDragAndDropPermissions(event)
      (0 until clip.itemCount).mapNotNull { index ->
        clip.getItemAt(index).uri?.takeIf { uri ->
          context.contentResolver.getType(uri)?.startsWith("image/") == true
        }?.toString()
      }
    } catch (_: SecurityException) {
      emptyList()
    }
    return if (imageUris.size == clip.itemCount) {
      listener(imageUris)
      true
    } else {
      false
    }
  }

  override fun onTextContextMenuItem(id: Int): Boolean {
    val pasting = id == android.R.id.paste || id == android.R.id.pasteAsPlainText
    if (readOnly && (id == android.R.id.cut || pasting)) {
      return false
    }
    val handled = when {
      id == android.R.id.copy || id == android.R.id.cut -> copyContext(id == android.R.id.cut)
      id == android.R.id.pasteAsPlainText -> {
        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
        pasteInterceptedText(clipboard?.primaryClip, foldLargeText = false)
      }
      pasting -> pasteContextOrImages()
      else -> false
    }
    return handled || super.onTextContextMenuItem(id)
  }

  private fun copyContext(cut: Boolean): Boolean {
    val start = minOf(selectionStart, selectionEnd).coerceAtLeast(0)
    val end = maxOf(selectionStart, selectionEnd).coerceAtMost(length())
    if (end <= start || clipboardFragment.isEmpty()) return false
    GoatComposerClipboard.write(context, text.substring(start, end), clipboardFragment)
    if (cut) text.delete(start, end)
    return true
  }

  private fun pasteContextOrImages(): Boolean {
    val payload = GoatComposerClipboard.read(context)
    val html = payload["html"] ?: ""
    val legacyFragment = html.contains("data-t3-context-fragment=") // goat-rename: legacy
    if (!payload["fragment"].isNullOrEmpty() ||
      legacyFragment ||
      html.contains("data-goat-context-fragment=")
    ) {
      pasteContextListener?.invoke(payload)
      return true
    }
    return pasteImagesOrInterceptedText()
  }

  private fun pasteImagesOrInterceptedText(): Boolean {
    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
    val clip = clipboard?.primaryClip
    val imageUris = buildList {
      if (clip != null) {
        for (index in 0 until clip.itemCount) {
          clip.getItemAt(index).uri?.let { uri ->
            val mimeType = context.contentResolver.getType(uri)
            if (mimeType?.startsWith("image/") == true) add(uri.toString())
          }
        }
      }
    }
    return when {
      imageUris.isNotEmpty() -> {
        pasteImagesListener?.invoke(imageUris)
        true
      }
      else -> pasteInterceptedText(clip)
    }
  }

  private fun countNormalizedLines(text: String): Int {
    if (text.isEmpty()) return 0
    val normalized = text.replace("\r\n", "\n").replace('\r', '\n')
    val end = if (normalized.length > 1 && normalized[normalized.length - 1] == '\n') {
      normalized.length - 1
    } else {
      normalized.length
    }
    var lines = 1
    for (index in 0 until end) {
      if (normalized[index] == '\n') lines += 1
    }
    return lines
  }

  private fun pasteInterceptedText(clip: ClipData?, foldLargeText: Boolean = true): Boolean {
    val text = if (textPasteThresholdBytes > 0 || textPasteThresholdLines > 0) clip?.plainText() else null
    if (text.isNullOrEmpty()) return false
    val start = minOf(selectionStart, selectionEnd).coerceIn(0, length())
    val end = maxOf(selectionStart, selectionEnd).coerceIn(start, length())
    val exceedsInputLimit = length().toLong() - (end - start) + text.length > maxInputChars
    val meetsByteThreshold = textPasteThresholdBytes > 0 && (
      text.length >= textPasteThresholdBytes ||
        text.toByteArray(Charsets.UTF_8).size >= textPasteThresholdBytes
      )
    val meetsLineThreshold = textPasteThresholdLines > 0 &&
      countNormalizedLines(text) >= textPasteThresholdLines
    val shouldFold = foldLargeText && (meetsByteThreshold || meetsLineThreshold)
    val shouldIntercept = exceedsInputLimit || shouldFold
    if (shouldIntercept) {
      pasteTextListener?.invoke(text, start, end)
    }
    // Let EditText perform ordinary pastes, retaining its native undo history.
    return shouldIntercept
  }

  // Match native paste's newlines, including empty items.
  // URI-backed clips stay native: coerceToText can read a provider synchronously.
  private fun ClipData.plainText(): String? {
    var joined: StringBuilder? = null
    for (index in 0 until itemCount) {
      val item = getItemAt(index)
      if (item.uri != null) return null
      val itemText = item.coerceToText(context) ?: continue
      if (joined == null) {
        joined = StringBuilder(itemText)
      } else {
        joined.append('\n').append(itemText)
      }
    }
    return joined?.toString()?.takeIf(String::isNotEmpty)
  }

  override fun onKeyShortcut(keyCode: Int, event: KeyEvent): Boolean {
    if (keyCode == KeyEvent.KEYCODE_V && event.isCtrlPressed && event.isShiftPressed) {
      return onTextContextMenuItem(android.R.id.pasteAsPlainText)
    }
    return super.onKeyShortcut(keyCode, event)
  }
}
