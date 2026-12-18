import ExpoModulesCore
import UIKit

/// Thin ExpoView adapter hosting `GoatBotRosterCoreView` (from `GoatMobileKit`) for React Native.
final class GoatBotRosterView: ExpoView {
  let onRosterAction = EventDispatcher()
  let onFirstPopulatedDisplay = EventDispatcher()
  let onUnsupported = EventDispatcher()

  let core = GoatBotRosterCoreView()

  var model: RosterModelData? { core.model }
  var grid: UIView { core.grid }
  var tiles: [String: RosterTileView] { core.tiles }
  var rows: [String: RosterRowView] { core.rows }
  var header: UILabel { core.header }
  var more: RosterControl { core.more }
  var measuredHeight: CGFloat { core.measuredHeight }
  var awaitingFirstFrame: Bool { core.awaitingFirstFrame }

  override var accessibilityElements: [Any]? {
    get { core.accessibilityElements }
    set { core.accessibilityElements = newValue }
  }

  required init(appContext: AppContext? = nil) {
    super.init(appContext: appContext)
    clipsToBounds = false
    isAccessibilityElement = false
    addSubview(core)
    core.onRosterAction = { [weak self] payload in self?.onRosterAction(payload) }
    core.onFirstPopulatedDisplay = { [weak self] payload in self?.onFirstPopulatedDisplay(payload) }
    core.onUnsupported = { [weak self] payload in self?.onUnsupported(payload) }
    core.onMeasuredHeightChange = { [weak self] height in
      self?.setStyleSize(nil, height: NSNumber(value: Double(height)))
    }
  }

  func setModelJson(_ json: String) {
    core.setModelJson(json)
  }

  override func setNeedsLayout() {
    super.setNeedsLayout()
    core.setNeedsLayout()
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    if core.frame != bounds {
      core.frame = bounds
    }
    core.layoutIfNeeded()
  }
}
