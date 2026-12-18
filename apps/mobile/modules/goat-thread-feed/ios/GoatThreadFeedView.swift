import ExpoModulesCore
import UIKit

/// Thin ExpoView adapter hosting `GoatThreadFeedCoreView` (from `GoatMobileKit`) for React Native.
final class GoatThreadFeedView: ExpoView {
  let onHistoryEdge = EventDispatcher()
  let onApprovalDecision = EventDispatcher()
  let onSteer = EventDispatcher()
  let onOpenThread = EventDispatcher()
  let onOpenArtifact = EventDispatcher()
  let onUseArtifactTemplate = EventDispatcher()
  let onOpenFileLink = EventDispatcher()
  let onOpenLink = EventDispatcher()
  let onOpenMedia = EventDispatcher()
  let onOpenTurnDiff = EventDispatcher()
  let onCopyCode = EventDispatcher()
  let onToggleRow = EventDispatcher()
  let onWebViewMessage = EventDispatcher()
  let onScrollPositionChange = EventDispatcher()
  let onVisibleRangeChange = EventDispatcher()
  let onBackgroundTap = EventDispatcher()
  let onRowAction = EventDispatcher()

  let core = GoatThreadFeedCoreView()

  var model: FeedModel { core.model }
  var collectionView: FeedCollectionView { core.collectionView }
  var anchor: PinnedTailAnchor { core.anchor }
  var webViews: FeedWebViewPool { core.webViews }
  var renderCache: FeedMarkdownRenderCache { core.renderCache }
  var theme: FeedTheme { core.theme }

  required init(appContext: AppContext? = nil) {
    super.init(appContext: appContext)
    addSubview(core)
    core.onHistoryEdge = { [weak self] payload in self?.onHistoryEdge(payload) }
    core.onApprovalDecision = { [weak self] payload in self?.onApprovalDecision(payload) }
    core.onSteer = { [weak self] payload in self?.onSteer(payload) }
    core.onOpenThread = { [weak self] payload in self?.onOpenThread(payload) }
    core.onOpenArtifact = { [weak self] payload in self?.onOpenArtifact(payload) }
    core.onUseArtifactTemplate = { [weak self] payload in self?.onUseArtifactTemplate(payload) }
    core.onOpenFileLink = { [weak self] payload in self?.onOpenFileLink(payload) }
    core.onOpenLink = { [weak self] payload in self?.onOpenLink(payload) }
    core.onOpenMedia = { [weak self] payload in self?.onOpenMedia(payload) }
    core.onOpenTurnDiff = { [weak self] payload in self?.onOpenTurnDiff(payload) }
    core.onCopyCode = { [weak self] payload in self?.onCopyCode(payload) }
    core.onToggleRow = { [weak self] payload in self?.onToggleRow(payload) }
    core.onWebViewMessage = { [weak self] payload in self?.onWebViewMessage(payload) }
    core.onScrollPositionChange = { [weak self] payload in self?.onScrollPositionChange(payload) }
    core.onVisibleRangeChange = { [weak self] payload in self?.onVisibleRangeChange(payload) }
    core.onBackgroundTap = { [weak self] payload in self?.onBackgroundTap(payload) }
    core.onRowAction = { [weak self] payload in self?.onRowAction(payload) }
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    if core.frame != bounds {
      core.frame = bounds
      core.layoutIfNeeded()
    }
  }

  func setThemeJson(_ json: String) { core.setThemeJson(json) }

  func setContentInsets(top: CGFloat? = nil, bottom: CGFloat? = nil) {
    core.setContentInsets(top: top, bottom: bottom)
  }

  func setContentPadding(left: CGFloat? = nil, right: CGFloat? = nil) {
    core.setContentPadding(left: left, right: right)
  }

  func setKeyboardDismissMode(_ mode: String) { core.setKeyboardDismissMode(mode) }
  func setKeyboardLiftMode(_ mode: String) { core.setKeyboardLiftMode(mode) }
  func setHistoryMode(_ mode: String) { core.setHistoryMode(mode) }
  func prepareForHistory() -> [String: Any] { core.prepareForHistory() }

  func applyRowBatch(
    _ json: String,
    resolve: @escaping ([String: Any]) -> Void,
    reject: @escaping (String, String) -> Void
  ) {
    core.applyRowBatch(json, resolve: resolve, reject: reject)
  }

  func applyRowBatch(
    _ dict: [String: Any],
    resolve: @escaping ([String: Any]) -> Void,
    reject: @escaping (String, String) -> Void
  ) {
    core.applyRowBatch(dict, resolve: resolve, reject: reject)
  }

  func applyRowBatch(_ json: String, completion: @escaping ([String: Any]) -> Void) {
    core.applyRowBatch(json, completion: completion)
  }

  @discardableResult
  func apply(_ decoded: JSONValue?) -> [String: Any] {
    core.apply(decoded)
  }

  func scrollToBottom(animated: Bool) { core.scrollToBottom(animated: animated) }

  @discardableResult
  func scrollToRow(_ rowId: String, position: String, animated: Bool) -> Bool {
    core.scrollToRow(rowId, position: position, animated: animated)
  }

  func evaluateInWebView(rowId: String, script: String, completion: @escaping (Bool) -> Void) {
    core.evaluateInWebView(rowId: rowId, script: script, completion: completion)
  }

  func handleBackgroundTap(at point: CGPoint) { core.handleBackgroundTap(at: point) }
  func emit(_ event: String, _ payload: [String: Any]) { core.emit(event, payload) }
  func isCollapsed(_ row: FeedRow) -> Bool { core.isCollapsed(row) }
  func toggle(row: FeedRow, collapsed: Bool) { core.toggle(row: row, collapsed: collapsed) }
  func scrollViewDidScroll(_ scrollView: UIScrollView) { core.scrollViewDidScroll(scrollView) }
  func scrollViewWillBeginDragging(_ scrollView: UIScrollView) { core.scrollViewWillBeginDragging(scrollView) }
  func scrollViewDidEndDragging(_ scrollView: UIScrollView, willDecelerate decelerate: Bool) {
    core.scrollViewDidEndDragging(scrollView, willDecelerate: decelerate)
  }
  func scrollViewDidEndDecelerating(_ scrollView: UIScrollView) { core.scrollViewDidEndDecelerating(scrollView) }
  func scrollViewDidEndScrollingAnimation(_ scrollView: UIScrollView) { core.scrollViewDidEndScrollingAnimation(scrollView) }
}
