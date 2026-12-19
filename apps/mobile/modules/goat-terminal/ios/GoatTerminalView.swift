import ExpoModulesCore
import UIKit

/// Thin ExpoView adapter hosting `GoatTerminalCoreView` (from `GoatMobileKit`) for React Native.
public final class GoatTerminalView: ExpoView {
  let onInput = EventDispatcher()
  let onResize = EventDispatcher()
  let onCapture = EventDispatcher()

  let core = GoatTerminalCoreView()

  var captureRequest: Double {
    get { core.captureRequest }
    set { core.captureRequest = newValue }
  }
  var terminalKey: String {
    get { core.terminalKey }
    set { core.terminalKey = newValue }
  }
  var initialBuffer: String {
    get { core.initialBuffer }
    set { core.initialBuffer = newValue }
  }
  var fontSize: CGFloat {
    get { core.fontSize }
    set { core.fontSize = newValue }
  }
  var focusRequest: Double {
    get { core.focusRequest }
    set { core.focusRequest = newValue }
  }
  var readOnly: Bool {
    get { core.readOnly }
    set { core.readOnly = newValue }
  }
  var autoFocus: Bool {
    get { core.autoFocus }
    set { core.autoFocus = newValue }
  }
  var appearanceScheme: String {
    get { core.appearanceScheme }
    set { core.appearanceScheme = newValue }
  }
  var themeConfig: String {
    get { core.themeConfig }
    set { core.themeConfig = newValue }
  }
  var backgroundColorHex: String {
    get { core.backgroundColorHex }
    set { core.backgroundColorHex = newValue }
  }
  var foregroundColorHex: String {
    get { core.foregroundColorHex }
    set { core.foregroundColorHex = newValue }
  }
  var mutedForegroundColorHex: String {
    get { core.mutedForegroundColorHex }
    set { core.mutedForegroundColorHex = newValue }
  }
  var sharedGrid: [Int] {
    get { core.sharedGrid }
    set { core.sharedGrid = newValue }
  }

  public required init(appContext: AppContext? = nil) {
    super.init(appContext: appContext)
    clipsToBounds = true
    addSubview(core)
    core.onInput = { [weak self] payload in self?.onInput(payload) }
    core.onResize = { [weak self] payload in self?.onResize(payload) }
    core.onCapture = { [weak self] payload in self?.onCapture(payload) }
  }

  public override func layoutSubviews() {
    super.layoutSubviews()
    if core.frame != bounds {
      core.frame = bounds
    }
    core.layoutIfNeeded()
  }

  func writeOutput(_ data: String, reset: Bool) {
    core.writeOutput(data, reset: reset)
  }

  func flushInputComposition(emit: Bool) -> String {
    core.flushInputComposition(emit: emit)
  }

  func applyPendingBuffer() {
    core.applyPendingBuffer()
  }
}
