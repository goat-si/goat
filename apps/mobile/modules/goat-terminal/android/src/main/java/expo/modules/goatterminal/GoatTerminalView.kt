package expo.modules.goatterminal

import android.annotation.SuppressLint
import android.content.Context
import android.view.ViewGroup
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView
import si.goat.mobile.terminal.GoatTerminalCoreView

/** Thin ExpoView host delegating libghostty-vt terminal rendering and input to :goat-terminal-core. */
@SuppressLint("ViewConstructor")
class GoatTerminalView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {
  override val shouldUseAndroidLayout = true

  private val onInput by EventDispatcher()
  private val onResize by EventDispatcher()
  private val onCapture by EventDispatcher()

  private val coreView = GoatTerminalCoreView(context, bridgeProvider = { GhosttyTerminalNativeBridge }).apply {
    onInput = { payload -> this@GoatTerminalView.onInput(payload) }
    onResize = { payload -> this@GoatTerminalView.onResize(payload) }
    onCapture = { payload -> this@GoatTerminalView.onCapture(payload) }
  }

  init {
    addView(
      coreView,
      LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT),
    )
  }

  var terminalKey: String
    get() = coreView.terminalKey
    set(value) { coreView.terminalKey = value }

  var initialBuffer: String
    get() = coreView.initialBuffer
    set(value) { coreView.initialBuffer = value }

  var fontSize: Float
    get() = coreView.fontSize
    set(value) { coreView.fontSize = value }

  var focusRequest: Double
    get() = coreView.focusRequest
    set(value) { coreView.focusRequest = value }

  var readOnly: Boolean
    get() = coreView.readOnly
    set(value) { coreView.readOnly = value }

  var autoFocus: Boolean
    get() = coreView.autoFocus
    set(value) { coreView.autoFocus = value }

  var appearanceScheme: String
    get() = coreView.appearanceScheme
    set(value) { coreView.appearanceScheme = value }

  var themeConfig: String
    get() = coreView.themeConfig
    set(value) { coreView.themeConfig = value }

  var backgroundColorHex: String
    get() = coreView.backgroundColorHex
    set(value) { coreView.backgroundColorHex = value }

  var foregroundColorHex: String
    get() = coreView.foregroundColorHex
    set(value) { coreView.foregroundColorHex = value }

  var mutedForegroundColorHex: String
    get() = coreView.mutedForegroundColorHex
    set(value) { coreView.mutedForegroundColorHex = value }

  var captureRequest: Double
    get() = coreView.captureRequest
    set(value) { coreView.captureRequest = value }

  var sharedGrid: List<Int>
    get() = coreView.sharedGrid
    set(value) { coreView.sharedGrid = value }

  fun writeOutput(data: String, reset: Boolean) = coreView.writeOutput(data, reset)
  fun flushComposition() = coreView.flushComposition()
  fun applyPendingBuffer() = coreView.applyPendingBuffer()
  fun cleanup() = coreView.cleanup()
}
