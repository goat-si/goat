import ExpoModulesCore
import UIKit

/// Thin ExpoView adapter hosting `GoatReviewDiffCoreView` (from `GoatMobileKit`) for React Native.
public final class GoatReviewDiffView: ExpoView {
  let onDebug = EventDispatcher()
  let onVisibleFileChange = EventDispatcher()
  let onToggleFile = EventDispatcher()
  let onToggleViewedFile = EventDispatcher()
  let onPressLine = EventDispatcher()
  let onToggleComment = EventDispatcher()
  let onPressNotice = EventDispatcher()
  let onPullToRefresh = EventDispatcher()

  let core = GoatReviewDiffCoreView()

  public required init(appContext: AppContext? = nil) {
    super.init(appContext: appContext)
    clipsToBounds = true
    addSubview(core)
    core.onDebug = { [weak self] payload in self?.onDebug(payload) }
    core.onVisibleFileChange = { [weak self] payload in self?.onVisibleFileChange(payload) }
    core.onToggleFile = { [weak self] payload in self?.onToggleFile(payload) }
    core.onToggleViewedFile = { [weak self] payload in self?.onToggleViewedFile(payload) }
    core.onPressLine = { [weak self] payload in self?.onPressLine(payload) }
    core.onToggleComment = { [weak self] payload in self?.onToggleComment(payload) }
    core.onPressNotice = { [weak self] payload in self?.onPressNotice(payload) }
    core.onPullToRefresh = { [weak self] payload in self?.onPullToRefresh(payload) }
  }

  public override func layoutSubviews() {
    super.layoutSubviews()
    if core.frame != bounds {
      core.frame = bounds
    }
    core.layoutIfNeeded()
  }

  func setRowsJson(_ rowsJson: String) { core.setRowsJson(rowsJson) }
  func setTokensJson(_ tokensJson: String) { core.setTokensJson(tokensJson) }
  func setTokensPatchJson(_ tokensPatchJson: String, completion: @escaping (Bool) -> Void) {
    core.setTokensPatchJson(tokensPatchJson, completion: completion)
  }
  func setTokensResetKey(_ tokensResetKey: String) { core.setTokensResetKey(tokensResetKey) }
  func setContentInsetTop(_ inset: CGFloat) { core.setContentInsetTop(inset) }
  func setContentInsetBottom(_ inset: CGFloat) { core.setContentInsetBottom(inset) }
  func setContentResetKey(_ contentResetKey: String) { core.setContentResetKey(contentResetKey) }
  func setCollapsedFileIdsJson(_ collapsedFileIdsJson: String) { core.setCollapsedFileIdsJson(collapsedFileIdsJson) }
  func setShowsViewedCheckbox(_ visible: Bool) { core.setShowsViewedCheckbox(visible) }
  func setViewedFileIdsJson(_ viewedFileIdsJson: String) { core.setViewedFileIdsJson(viewedFileIdsJson) }
  func setSelectedRowIdsJson(_ selectedRowIdsJson: String) { core.setSelectedRowIdsJson(selectedRowIdsJson) }
  func setCollapsedCommentIdsJson(_ collapsedCommentIdsJson: String) {
    core.setCollapsedCommentIdsJson(collapsedCommentIdsJson)
  }
  func setAppearanceScheme(_ appearanceScheme: String) { core.setAppearanceScheme(appearanceScheme) }
  func setThemeJson(_ themeJson: String) { core.setThemeJson(themeJson) }
  func setStyleJson(_ styleJson: String) { core.setStyleJson(styleJson) }
  func setRowHeight(_ rowHeight: CGFloat) { core.setRowHeight(rowHeight) }
  func setContentWidth(_ contentWidth: CGFloat) { core.setContentWidth(contentWidth) }
  func setInitialRowIndex(_ initialRowIndex: Double) { core.setInitialRowIndex(initialRowIndex) }
  func scrollToFile(_ fileId: String, animated: Bool) { core.scrollToFile(fileId, animated: animated) }
  func setInitialFileId(_ fileId: String) { core.setInitialFileId(fileId) }
  func scrollToTop(animated: Bool) { core.scrollToTop(animated: animated) }
  func setScrollEnabled(_ enabled: Bool) { core.setScrollEnabled(enabled) }
  func setBounces(_ bounces: Bool) { core.setBounces(bounces) }
  func setRefreshEnabled(_ enabled: Bool) { core.setRefreshEnabled(enabled) }
  func setRefreshing(_ refreshing: Bool) { core.setRefreshing(refreshing) }
}
