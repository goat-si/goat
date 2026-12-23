package si.goat.mobile.terminal

import android.content.ComponentCallbacks2
import android.content.Context
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.Typeface
import android.text.InputType
import android.view.Choreographer
import android.view.View
import android.view.ViewGroup
import android.view.accessibility.AccessibilityNodeInfo
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import android.widget.FrameLayout
import kotlin.math.max

open class GoatTerminalCoreView(
  context: Context,
  private val bridgeProvider: () -> TerminalNativeBridge = { TerminalNativeBridges.ghostty() },
) : FrameLayout(context) {
  private val bridge: TerminalNativeBridge get() = bridgeProvider()
  private companion object {
    /** Replay history kept under memory pressure (TerminalOutputBuffer keeps up to 512 KiB otherwise). */
    const val TRIMMED_REPLAY_BYTES = 64 * 1024

    /** More rows than the scrollback can hold. */
    const val SCROLL_TO_BOTTOM_ROWS = 1_000_000
  }

  private val container = FrameLayout(context)
  private val terminalCanvas = TerminalCanvasView(context)

  // Newer Android can request autofill even with importantForAutofill=no.
  // Reporting no autofill type keeps terminal input out of credential autofill.
  // Explicit types: the field and its watcher refer to each other, which Kotlin cannot infer.
  private val inputView: EditText = object : EditText(context) {
    override fun getAutofillType(): Int = View.AUTOFILL_TYPE_NONE

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection? =
      super.onCreateInputConnection(outAttrs)?.let { textInput.wrap(it) }
  }
  var onInput: ((Map<String, Any>) -> Unit)? = null
  var onResize: ((Map<String, Any>) -> Unit)? = null
  var onCapture: ((Map<String, Any>) -> Unit)? = null
  var captureRequest: Double = 0.0
    set(value) {
      if (field == value || value <= 0) return
      field = value
      val frame = if (terminalHandle == 0L) null else TerminalFrame.decode(bridge.nativeSnapshot(terminalHandle))
      onCapture?.invoke(mapOf("text" to frame?.capturedText().orEmpty()))
    }

  /** What is on screen now, as plain text. */
  fun screenText(): String =
    if (terminalHandle == 0L) "" else TerminalFrame.decode(bridge.nativeSnapshot(terminalHandle))?.screenText().orEmpty()

  /**
   * Set by an app that reads the keyboard itself. Taps go there with what they hit, and this view never takes focus or
   * moves the keyboard.
   */
  var onTap: ((TerminalTap) -> Unit)? = null
    set(value) {
      field = value
      val ownsKeyboard = value == null
      inputView.isEnabled = ownsKeyboard && !readOnly
      inputView.isFocusable = ownsKeyboard
      inputView.isFocusableInTouchMode = ownsKeyboard
      terminalCanvas.isFocusable = ownsKeyboard
      terminalCanvas.isFocusableInTouchMode = ownsKeyboard
    }

  /** Text the keyboard is still composing outside this view, drawn at the cursor. */
  var composingText: String
    get() = terminalCanvas.composingText
    set(value) {
      terminalCanvas.composingText = value
    }

  /** Text a program puts on the clipboard (OSC 52). Only new output counts, and only while the terminal is on screen. */
  var onClipboardWrite: ((String) -> Unit)? = null
  private val clipboardScanner = TerminalOsc52Scanner()
  private val scrollEncoder = TerminalScrollEncoder()

  /** Moves the history, or tells the program that has the screen. Positive [delta] is toward newer text. */
  private fun scrollRows(delta: Int, col: Int, row: Int) {
    if (terminalHandle == 0L) return
    val cellWidth = terminalCanvas.cellWidthPx.toInt()
    val cellHeight = terminalCanvas.cellHeightPx.toInt()
    val sent = scrollEncoder.encode(bridge.nativeModes(terminalHandle), delta, col, row, cellWidth, cellHeight)
    if (sent == null) {
      bridge.nativeScroll(terminalHandle, delta)
      renderSnapshot()
    } else if (sent.isNotEmpty() && !readOnly) {
      onInput?.invoke(mapOf("data" to sent))
    }
  }

  private fun programScrolls(): Boolean =
    terminalHandle != 0L && bridge.nativeModes(terminalHandle) and (TerminalModes.MOUSE or TerminalModes.ALTERNATE_SCREEN) != 0

  fun scrollToBottom() {
    if (terminalHandle == 0L) return
    bridge.nativeScroll(terminalHandle, SCROLL_TO_BOTTOM_ROWS)
    renderSnapshot()
  }
  private var terminalHandle = 0L
  private var fedBuffer = ""
  private var streamedOutput: TerminalOutputBuffer? = null
  private var cols = 0
  private var rows = 0
  private var measuredCols = 0
  private var measuredRows = 0
  private val textInput: TerminalTextInputWatcher =
    TerminalTextInputWatcher(inputView, { readOnly }) { data -> onInput?.invoke(mapOf("data" to data)) }
  private var isCleanedUp = false
  private var backgroundColorValue = Color.parseColor("#24292E")
  private var foregroundColorValue = Color.parseColor("#D1D5DA")
  private var mutedForegroundColorValue = Color.parseColor("#959DA5")
  private var cursorColorValue = Color.parseColor("#009FFF")
  private var paletteColors = IntArray(0)

  // Output renders at most once per display frame and never while the view is hidden (TerminalRenderScheduler).
  private val frameCallback: Choreographer.FrameCallback = Choreographer.FrameCallback {
    if (renderScheduler.onFrame()) drawSnapshot()
  }
  private val renderScheduler: TerminalRenderScheduler = TerminalRenderScheduler(
    requestFrame = { Choreographer.getInstance().postFrameCallback(frameCallback) },
    cancelFrame = { Choreographer.getInstance().removeFrameCallback(frameCallback) },
  )
  private var attached = false
  private var shownToUser = false
  private val memoryCallbacks = object : ComponentCallbacks2 {
    override fun onTrimMemory(level: Int) = trimMemory(level)
    override fun onConfigurationChanged(newConfig: Configuration) {}
    @Suppress("OVERRIDE_DEPRECATION")
    override fun onLowMemory() = trimMemory(TerminalTrimLevel.COMPLETE)
  }

  var terminalKey: String = ""
    set(value) {
      if (field == value) return
      field = value
      contentDescription = "goat-terminal-$value"
      recreateTerminal()
    }

  var initialBuffer: String = ""
    set(value) {
      if (field == value) return
      field = value
      hasPendingBuffer = true
    }
  private var hasPendingBuffer = false

  var sharedGrid: List<Int> = emptyList()
    set(value) {
      if (field == value) return
      field = value
      applyGrid()
    }

  var fontSize: Float = 10f
    set(value) {
      if (field == value) return
      field = value
      terminalCanvas.fontSizeSp = value
      inputView.textSize = max(value, 13f)
      emitResize()
    }

  var appearanceScheme: String = "dark"

  var themeConfig: String = ""
    set(value) {
      if (field == value) return
      field = value
      parseThemeConfig(value)
      applyTheme()
    }

  var focusRequest: Double = 0.0
    set(value) {
      val previous = field
      field = value
      if (value != previous && value > 0) {
        requestKeyboardFocus()
      }
    }

  var readOnly: Boolean = false
    set(value) {
      if (field == value) return
      field = value
      if (onTap != null) return
      inputView.isEnabled = !value
      if (value) {
        flushComposition()
        inputView.clearFocus()
        hideKeyboard()
      }
    }

  private var autoFocusInitialized = false
  var autoFocus: Boolean = true
    set(value) {
      if (autoFocusInitialized && field == value) return
      autoFocusInitialized = true
      field = value
      if (value) {
        requestKeyboardFocus()
      } else {
        inputView.clearFocus()
        hideKeyboard()
      }
    }

  var backgroundColorHex: String = "#24292E"
    set(value) {
      if (field == value) return
      field = value
      backgroundColorValue = parseColor(value, backgroundColorValue)
      applyTheme()
    }

  var foregroundColorHex: String = "#D1D5DA"
    set(value) {
      if (field == value) return
      field = value
      foregroundColorValue = parseColor(value, foregroundColorValue)
      applyTheme()
    }

  var mutedForegroundColorHex: String = "#959DA5"
    set(value) {
      if (field == value) return
      field = value
      mutedForegroundColorValue = parseColor(value, mutedForegroundColorValue)
    }

  init {
    terminalCanvas.fontSizeSp = fontSize
    terminalCanvas.onRequestKeyboard = { requestKeyboardFocus() }
    terminalCanvas.onTapCell = { col, row ->
      if (terminalHandle != 0L) {
        onTap?.let { tap -> bridge.nativeTapTarget(terminalHandle, col, row)?.let(TerminalTap::decode)?.let(tap) }
      }
    }
    terminalCanvas.onScrollRows = ::scrollRows
    terminalCanvas.scrollsWithMomentum = { !programScrolls() }
    terminalCanvas.onCellMetricsChanged = { emitResize() }
    terminalCanvas.selectionDelegate = object : TerminalSelectionDelegate {
      override fun selectWordAt(col: Int, row: Int): Boolean {
        if (terminalHandle == 0L) return false
        val selected = bridge.nativeSelectWordAt(terminalHandle, col, row)
        if (selected) renderSnapshot()
        return selected
      }

      override fun extendSelection(anchorCol: Int, anchorRow: Int, col: Int, row: Int) {
        if (terminalHandle == 0L) return
        bridge.nativeExtendSelection(terminalHandle, anchorCol, anchorRow, col, row)
        renderSnapshot()
      }

      override fun selectAll(): Boolean {
        if (terminalHandle == 0L) return false
        val selected = bridge.nativeSelectAll(terminalHandle)
        if (selected) renderSnapshot()
        return selected
      }

      override fun clearSelection() {
        if (terminalHandle == 0L) return
        bridge.nativeClearSelection(terminalHandle)
        renderSnapshot()
      }

      override fun selectionText(): String? =
        if (terminalHandle == 0L) {
          null
        } else {
          bridge.nativeGetSelectionText(terminalHandle)?.let { String(it, Charsets.UTF_8) }
        }
    }

    configureInputView()
    container.addView(
      terminalCanvas,
      FrameLayout.LayoutParams(
        ViewGroup.LayoutParams.MATCH_PARENT,
        ViewGroup.LayoutParams.MATCH_PARENT,
      ),
    )
    container.addView(inputView, FrameLayout.LayoutParams(1, 1))
    addView(
      container,
      LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT),
    )
    applyTheme()
  }

  override fun onSizeChanged(width: Int, height: Int, oldWidth: Int, oldHeight: Int) {
    super.onSizeChanged(width, height, oldWidth, oldHeight)
    if (width != oldWidth || height != oldHeight) emitResize()
  }

  override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
    super.onMeasure(widthMeasureSpec, heightMeasureSpec)
    val childWidthSpec = MeasureSpec.makeMeasureSpec(measuredWidth, MeasureSpec.EXACTLY)
    val childHeightSpec = MeasureSpec.makeMeasureSpec(measuredHeight, MeasureSpec.EXACTLY)
    container.measure(childWidthSpec, childHeightSpec)
  }

  override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
    container.layout(0, 0, right - left, bottom - top)
    if (changed) emitResize()
  }

  override fun onAttachedToWindow() {
    super.onAttachedToWindow()
    attached = true
    // Seeded here too: onVisibilityAggregated only reports changes from now on.
    shownToUser = isShown && windowVisibility == View.VISIBLE
    context.applicationContext.registerComponentCallbacks(memoryCallbacks)
    updateRenderingVisibility()
  }

  override fun onDetachedFromWindow() {
    attached = false
    updateRenderingVisibility()
    context.applicationContext.unregisterComponentCallbacks(memoryCallbacks)
    super.onDetachedFromWindow()
  }

  // Covers this view, its ancestors (a hidden tab) and the window (the activity stopped, the app in the background).
  override fun onVisibilityAggregated(isVisible: Boolean) {
    super.onVisibilityAggregated(isVisible)
    shownToUser = isVisible
    updateRenderingVisibility()
  }

  private fun updateRenderingVisibility() {
    val visible = attached && shownToUser && !isCleanedUp
    renderScheduler.setVisible(visible)
    terminalCanvas.setRenderingActive(visible)
    // A grid dropped by a memory trim is rebuilt before the first draw, so the view never shows empty.
    if (visible && !terminalCanvas.hasFrame()) renderSnapshot()
  }

  private fun trimMemory(level: Int) {
    val action = terminalTrimAction(level)
    if (action == TerminalTrimAction.NONE) return
    if (!renderScheduler.visible && !terminalCanvas.hasActiveSelection() && terminalCanvas.hasFrame()) {
      terminalCanvas.dropFrame()
      renderScheduler.invalidate()
    }
    if (action == TerminalTrimAction.RETAINED_OUTPUT) streamedOutput?.trimTo(TRIMMED_REPLAY_BYTES)
  }

  /** TalkBack reads the drawn screen; the text is built only when it asks. */
  override fun onInitializeAccessibilityNodeInfo(info: AccessibilityNodeInfo) {
    super.onInitializeAccessibilityNodeInfo(info)
    if (onTap != null) info.text = screenText()
  }

  fun flushComposition(): String {
    inputView.clearComposingText()
    textInput.reset()
    return ""
  }

  fun cleanup() {
    if (isCleanedUp) return
    isCleanedUp = true
    updateRenderingVisibility()
    context.applicationContext.unregisterComponentCallbacks(memoryCallbacks)
    inputView.setOnEditorActionListener(null)
    terminalCanvas.onScrollRows = null
    terminalCanvas.onRequestKeyboard = null
    terminalCanvas.onTapCell = null
    terminalCanvas.onCellMetricsChanged = null
    terminalCanvas.selectionDelegate = null
    destroyTerminal()
  }

  private fun configureInputView() {
    inputView.setSingleLine(true)
    inputView.setTextColor(Color.TRANSPARENT)
    inputView.setHintTextColor(Color.TRANSPARENT)
    inputView.setBackgroundColor(Color.TRANSPARENT)
    inputView.typeface = Typeface.MONOSPACE
    inputView.textSize = max(fontSize, 13f)
    inputView.alpha = 0.01f
    inputView.isFocusableInTouchMode = true
    inputView.imeOptions = EditorInfo.IME_ACTION_SEND or
      EditorInfo.IME_FLAG_NO_EXTRACT_UI or
      EditorInfo.IME_FLAG_NO_FULLSCREEN or
      EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
    // A password variation makes Korean, Japanese and Chinese keyboards switch to Latin only;
    // their composition is mirrored by TerminalTextInputWatcher instead.
    inputView.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
    inputView.setPadding(0, 0, 0, 0)
    inputView.setOnEditorActionListener(
      TerminalEnterListener({ readOnly }) {
        // Enter must send CR: raw-mode TUIs treat LF as Ctrl+J (insert newline).
        onInput?.invoke(mapOf("data" to "\r"))
        textInput.reset()
      },
    )
    inputView.setOnKeyListener(
      createTerminalHardwareKeyListener({ readOnly }) { sequence ->
        // A hardware key moves the shell's cursor or line, past the keyboard's context.
        textInput.reset()
        onInput?.invoke(mapOf("data" to sequence))
      },
    )
    inputView.addTextChangedListener(textInput)
  }

  @Suppress("ComplexCondition")
  private fun emitResize() {
    if (
      width <= 0 ||
      height <= 0 ||
      terminalCanvas.width <= 0 ||
      terminalCanvas.height <= 0 ||
      isCleanedUp
    ) {
      return
    }
    val nextCols = (terminalCanvas.usableWidth() / terminalCanvas.cellWidthPx)
      .toInt()
      .coerceIn(2, 400)
    val nextRows = (terminalCanvas.usableHeight() / terminalCanvas.cellHeightPx)
      .toInt()
      .coerceIn(2, 200)
    if (nextCols != measuredCols || nextRows != measuredRows) {
      measuredCols = nextCols
      measuredRows = nextRows
      onResize?.invoke(mapOf("cols" to measuredCols, "rows" to measuredRows))
    }
    applyGrid()
  }

  private fun applyGrid() {
    if (measuredCols <= 0 || measuredRows <= 0 || isCleanedUp) return
    val shared = sharedGrid.takeIf { it.size == 2 && it[0] > 0 && it[1] > 0 }
    val nextCols = shared?.get(0)?.coerceAtMost(measuredCols) ?: measuredCols
    val nextRows = shared?.get(1)?.coerceAtMost(measuredRows) ?: measuredRows
    if (nextCols == cols && nextRows == rows && terminalHandle != 0L) return
    cols = nextCols
    rows = nextRows
    val created = terminalHandle == 0L
    val response = if (created) {
      createTerminal()
      ByteArray(0)
    } else {
      bridge.nativeResize(
        terminalHandle,
        cols,
        rows,
        terminalCanvas.cellWidthPx.toInt(),
        terminalCanvas.cellHeightPx.toInt(),
      )
    }
    emitResponse(response)
    if (!hasPendingBuffer) feedPendingBuffer()
    // Coalesce sharedGrid resize redraws onto the next display frame to avoid layout thrash.
    if (created) renderSnapshot() else renderScheduler.invalidate()
  }

  @Suppress("ComplexCondition")
  private fun createTerminal() {
    if (terminalHandle != 0L || cols <= 0 || rows <= 0 || isCleanedUp) return
    terminalHandle = bridge.nativeCreate(
      cols,
      rows,
      terminalCanvas.cellWidthPx.toInt(),
      terminalCanvas.cellHeightPx.toInt(),
      foregroundColorValue,
      backgroundColorValue,
      cursorColorValue,
      paletteColors,
    )
    fedBuffer = ""
    // A replay repeats old device queries (DA, DSR, OSC colors); answering them would type the
    // replies into the live shell, so a fresh terminal replays without replies, as on the web.
    streamedOutput?.let { output -> feedOutput(output.data, replay = true) }
  }

  private fun recreateTerminal() {
    if (terminalHandle == 0L) return
    textInput.reset()
    destroyTerminal()
    createTerminal()
    if (!hasPendingBuffer) feedPendingBuffer()
    renderSnapshot()
  }

  private fun destroyTerminal() {
    if (terminalHandle == 0L) return
    bridge.nativeDestroy(terminalHandle)
    terminalHandle = 0L
    fedBuffer = ""
    terminalCanvas.resetSelectionState()
  }

  fun applyPendingBuffer() {
    if (!hasPendingBuffer) return
    hasPendingBuffer = false
    feedPendingBuffer()
  }

  private fun feedPendingBuffer() {
    if (streamedOutput != null || terminalHandle == 0L || initialBuffer == fedBuffer) return
    if (!initialBuffer.startsWith(fedBuffer)) {
      recreateTerminal()
      if (terminalHandle == 0L) return
    }
    val suffix = initialBuffer.substring(fedBuffer.length)
    if (suffix.isNotEmpty()) {
      val response = bridge.nativeFeed(terminalHandle, suffix.toByteArray(Charsets.UTF_8))
      // The first feed of a fresh terminal is a replay; only continuations answer queries.
      if (fedBuffer.isNotEmpty()) emitResponse(response)
      // New output invalidates an active selection (matches the web drawer);
      // otherwise the copy toolbar drifts out of sync with the grid.
      if (terminalCanvas.hasActiveSelection()) {
        bridge.nativeClearSelection(terminalHandle)
        terminalCanvas.resetSelectionState()
      }
    }
    fedBuffer = initialBuffer
    renderSnapshot()
  }

  /** [replay]: the host repeats old output, whose questions must not be answered again. */
  fun writeOutput(data: String, reset: Boolean, replay: Boolean = false) {
    if (isCleanedUp) return
    val output = streamedOutput ?: TerminalOutputBuffer()
    val bytes = data.toByteArray(Charsets.UTF_8)
    output.write(bytes, reset)
    streamedOutput = output
    // What the host repeats was copied long ago. Copying it again would replace what the person copied since.
    if (reset || replay) clipboardScanner.reset()
    else if (onClipboardWrite != null) {
      val copied = clipboardScanner.scan(data).lastOrNull()
      if (copied != null && !readOnly && renderScheduler.visible) onClipboardWrite?.invoke(copied)
    }
    if (reset) {
      recreateTerminal()
    } else if (terminalHandle != 0L) {
      // Fed at once (replies to device queries keep their timing); drawn once per frame.
      feedOutput(bytes, replay)
      renderScheduler.invalidate()
    }
  }

  private fun feedOutput(data: ByteArray, replay: Boolean = false) {
    if (terminalHandle == 0L || data.isEmpty()) return
    val response = bridge.nativeFeed(terminalHandle, data)
    if (!replay) emitResponse(response)
    if (terminalCanvas.hasActiveSelection()) {
      bridge.nativeClearSelection(terminalHandle)
      terminalCanvas.resetSelectionState()
    }
  }

  // Renders now when visible (gestures and selection read the new grid at once), else when the view shows again.
  private fun renderSnapshot() {
    if (renderScheduler.visible) {
      drawSnapshot()
      renderScheduler.rendered()
    } else {
      renderScheduler.invalidate()
    }
  }

  private fun drawSnapshot() {
    if (terminalHandle == 0L) return
    TerminalFrame.decode(
      bridge.nativeSnapshot(terminalHandle)
    )?.let(terminalCanvas::setFrame)
  }

  private fun emitResponse(response: ByteArray) {
    if (!readOnly && response.isNotEmpty()) {
      onInput?.invoke(mapOf("data" to String(response, Charsets.UTF_8)))
    }
  }

  private fun requestKeyboardFocus() {
    if (readOnly || onTap != null) return
    inputView.requestFocus()
    val inputMethodManager = context.getSystemService(
      Context.INPUT_METHOD_SERVICE
    ) as? InputMethodManager
    inputMethodManager?.showSoftInput(inputView, InputMethodManager.SHOW_IMPLICIT)
  }

  private fun hideKeyboard() {
    val inputMethodManager = context.getSystemService(
      Context.INPUT_METHOD_SERVICE
    ) as? InputMethodManager
    inputMethodManager?.hideSoftInputFromWindow(windowToken, 0)
  }

  private fun applyTheme() {
    setBackgroundColor(backgroundColorValue)
    container.setBackgroundColor(backgroundColorValue)
    terminalCanvas.setBackgroundColor(backgroundColorValue)
    if (terminalHandle != 0L) {
      bridge.nativeSetTheme(
        terminalHandle,
        foregroundColorValue,
        backgroundColorValue,
        cursorColorValue,
        paletteColors,
      )
      renderSnapshot()
    }
  }

  @Suppress("LoopWithTooManyJumpStatements")
  private fun parseThemeConfig(config: String) {
    val palette = sortedMapOf<Int, Int>()
    for (line in config.lineSequence()) {
      val parts = line.split('=', limit = 2)
      if (parts.size != 2) continue
      val key = parts[0].trim()
      val value = parts[1].trim()
      when (key) {
        "cursor-color" -> cursorColorValue = parseColor(value, cursorColorValue)
        "palette" -> {
          val paletteParts = value.split('=', limit = 2)
          val index = paletteParts.firstOrNull()?.trim()?.toIntOrNull() ?: continue
          val color = paletteParts.getOrNull(1)?.trim() ?: continue
          if (index in 0..255) palette[index] = parseColor(color, foregroundColorValue)
        }
      }
    }
    if (palette.isNotEmpty()) {
      val lastIndex = palette.lastKey()
      paletteColors = IntArray(lastIndex + 1) { index ->
        palette[index] ?: foregroundColorValue
      }
    }
  }

  private fun parseColor(value: String, fallback: Int): Int =
    try {
      Color.parseColor(value)
    } catch (_: IllegalArgumentException) {
      fallback
    }
}
