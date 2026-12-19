#if canImport(UIKit)
import UIKit
import WebKit

/// The one WebView pool for html renders and MCP apps: at most `WebViewLru` caps live views
/// (2, 1 after a memory warning, 0 in the background). Each row keeps its own navigation rule;
/// messages pass through unchanged (the secret checks stay in the existing TypeScript).
final class FeedWebViewPool: NSObject, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler {
  private(set) var lru = WebViewLru()
  private var views: [ExactRowID: WKWebView] = [:]
  private var rows: [ExactRowID: FeedRow] = [:]
  private var rowIdByView: [ObjectIdentifier: ExactRowID] = [:]
  private var lastTouchEndAt: Date = .distantPast
  /// Rows whose WebView was taken away; their cells show the restore control.
  var onEvicted: ((String) -> Void)?
  var onMessage: ((String, String) -> Void)?
  var onOpenLink: ((String, String) -> Void)?
  var theme = FeedTheme.fallback

  static let shimScript = "(function(){if(window.ReactNativeWebView)return;window.ReactNativeWebView={postMessage:function(data){window.webkit.messageHandlers.ReactNativeWebView.postMessage(String(data));}};})();"

  var liveRowIds: [String] { lru.live }

  /// A live WebView for the row, or nil while the pool cannot grant one.
  func acquire(_ row: FeedRow) -> WKWebView? {
    let key = ExactRowID(row.id)
    let result = lru.touch(row.id)
    evict(result.evicted)
    guard result.granted else { return nil }
    if let view = views[key], rows[key] == row { return view }
    if let stale = views.removeValue(forKey: key) { tearDown(stale) }
    let view = makeWebView(for: row)
    views[key] = view
    rows[key] = row
    rowIdByView[ObjectIdentifier(view)] = key
    load(row, into: view)
    return view
  }

  func setPressure(_ pressure: WebViewPressure) { evict(lru.setPressure(pressure)) }

  func remove(_ rowId: String) {
    let key = ExactRowID(rowId)
    lru.remove(rowId)
    rows[key] = nil
    if let view = views.removeValue(forKey: key) { tearDown(view) }
  }

  func evaluate(_ rowId: String, script: String, completion: @escaping (Bool) -> Void) {
    guard let view = views[ExactRowID(rowId)] else { return completion(false) }
    view.evaluateJavaScript(script) { _, error in completion(error == nil) }
  }

  func noteTouch() { lastTouchEndAt = Date() }

  private func evict(_ ids: [String]) {
    for id in ids {
      let key = ExactRowID(id)
      rows[key] = nil
      if let view = views.removeValue(forKey: key) { tearDown(view) }
      onEvicted?(id)
    }
  }

  private func tearDown(_ view: WKWebView) {
    rowIdByView[ObjectIdentifier(view)] = nil
    view.stopLoading()
    view.navigationDelegate = nil
    view.uiDelegate = nil
    view.configuration.userContentController.removeAllScriptMessageHandlers()
    view.removeFromSuperview()
  }

  private func makeWebView(for row: FeedRow) -> WKWebView {
    let config = WKWebViewConfiguration()
    config.websiteDataStore = WKWebsiteDataStore.nonPersistent()
    config.preferences.javaScriptCanOpenWindowsAutomatically = false
    config.allowsInlineMediaPlayback = true
    config.mediaTypesRequiringUserActionForPlayback = .all
    let content = config.userContentController
    content.add(FeedWeakMessageHandler(self), name: "ReactNativeWebView")
    content.addUserScript(WKUserScript(source: Self.shimScript, injectionTime: .atDocumentStart, forMainFrameOnly: true))
    if row.kind == .htmlRender, let preload = row.string("preloadScript") {
      content.addUserScript(WKUserScript(source: preload, injectionTime: .atDocumentStart, forMainFrameOnly: true))
    }
    let view = WKWebView(frame: .zero, configuration: config)
    view.navigationDelegate = self
    view.uiDelegate = self
    view.isOpaque = false
    view.backgroundColor = .clear
    view.scrollView.backgroundColor = .clear
    view.scrollView.bounces = false
    view.allowsBackForwardNavigationGestures = false
    view.accessibilityLabel = row.string("title")
    return view
  }

  private func load(_ row: FeedRow, into view: WKWebView) {
    if row.kind == .htmlRender, let uri = row.string("uri"), let url = URL(string: uri) {
      view.load(URLRequest(url: url))
    } else if row.kind == .mcpApp, let document = row.string("document") {
      view.loadHTMLString(document, baseURL: nil)
    }
  }

  func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
               decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
    guard let rowId = rowIdByView[ObjectIdentifier(webView)], let row = rows[rowId] else { return decisionHandler(.cancel) }
    let url = action.request.url?.absoluteString ?? ""
    let allowed: Bool
    if row.kind == .htmlRender {
      allowed = FeedNavigationPolicy.htmlRenderAllows(url: url, uri: row.string("uri") ?? "")
    } else {
      let domains = row.fields["frameDomains"]?.array?.compactMap(\.string) ?? []
      allowed = FeedNavigationPolicy.mcpAppAllows(url: url, isTopFrame: action.targetFrame?.isMainFrame ?? true,
                                                  appUri: row.string("appUri") ?? "", frameDomains: domains)
    }
    decisionHandler(allowed ? .allow : .cancel)
  }

  /// Popups never open a window; an html render's link opens outside only right after a real touch.
  func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
               for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
    guard let rowId = rowIdByView[ObjectIdentifier(webView)], rows[rowId]?.kind == .htmlRender,
          Date().timeIntervalSince(lastTouchEndAt) <= 1.5, let url = action.request.url?.absoluteString,
          feedIsHttpUrl(url) else { return nil }
    onOpenLink?(rowId.raw, url)
    return nil
  }

  func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    guard let rowId = rowIdByView[ObjectIdentifier(webView)], let script = rows[rowId]?.string("themeScript") else { return }
    webView.evaluateJavaScript(script)
  }

  func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
    // Reloading here loops when the system keeps killing the process under memory pressure. Release the view
    // and let the row show its restore control (the same as Android's render-process-gone handling).
    guard let rowId = rowIdByView[ObjectIdentifier(webView)], rows[rowId] != nil else { return }
    lru.remove(rowId.raw)
    rows[rowId] = nil
    if let view = views.removeValue(forKey: rowId) { tearDown(view) }
    onEvicted?(rowId.raw)
  }

  func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
    guard message.frameInfo.isMainFrame, let webView = message.webView,
          let rowId = rowIdByView[ObjectIdentifier(webView)], let data = message.body as? String else { return }
    onMessage?(rowId.raw, data)
  }
}

/// `WKUserContentController` retains its handlers; this keeps the pool releasable.
private final class FeedWeakMessageHandler: NSObject, WKScriptMessageHandler {
  weak var target: WKScriptMessageHandler?
  init(_ target: WKScriptMessageHandler) { self.target = target }
  func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
    target?.userContentController(controller, didReceive: message)
  }
}

/// Hosts the pooled WebView for one row at the row's height, or the restore control after eviction.
final class FeedWebViewCell: FeedCell {
  private let container = UIView()
  private let restore = UIButton(type: .system)
  private var height: NSLayoutConstraint!
  private weak var hosted: WKWebView?

  override func setup() {
    container.layer.cornerRadius = 12
    container.clipsToBounds = true
    container.layer.borderWidth = 1
    height = container.heightAnchor.constraint(equalToConstant: 120)
    height.priority = .init(999)
    height.isActive = true
    restore.addAction(UIAction { [weak self] _ in self?.attach() }, for: .touchUpInside)
    container.addSubview(restore)
    restore.translatesAutoresizingMaskIntoConstraints = false
    NSLayoutConstraint.activate([
      restore.centerXAnchor.constraint(equalTo: container.centerXAnchor),
      restore.centerYAnchor.constraint(equalTo: container.centerYAnchor),
    ])
    stack.addArrangedSubview(container)
    // Popups may open a link only right after a real touch (same rule as the RN html render).
    let touch = FeedTap { [weak self] in self?.host?.webViews.noteTouch() }
    touch.cancelsTouchesInView = false
    container.addGestureRecognizer(touch)
  }

  override func render(_ row: FeedRow) {
    height.constant = CGFloat(row.fields["height"]?.number ?? 120)
    container.backgroundColor = theme.color("card")
    container.layer.borderColor = theme.color("borderSubtle").cgColor
    var config = UIButton.Configuration.plain()
    config.image = UIImage(systemName: "arrow.clockwise")
    config.title = row.string("restoreLabel")
    config.imagePadding = 6
    config.baseForegroundColor = theme.color("foregroundSecondary")
    restore.configuration = config
    attach()
  }

  /// Takes the row's WebView from the pool, or shows the restore control when none is granted.
  func attach() {
    guard let row, let pool = host?.webViews else { return }
    if let view = pool.acquire(row) {
      if view.superview !== container {
        view.removeFromSuperview()
        container.insertSubview(view, at: 0)
        view.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
          view.topAnchor.constraint(equalTo: container.topAnchor),
          view.bottomAnchor.constraint(equalTo: container.bottomAnchor),
          view.leadingAnchor.constraint(equalTo: container.leadingAnchor),
          view.trailingAnchor.constraint(equalTo: container.trailingAnchor),
        ])
      }
      hosted = view
      restore.isHidden = true
    } else {
      showRestore()
    }
  }

  func showRestore() {
    hosted?.removeFromSuperview()
    hosted = nil
    restore.isHidden = false
  }

  var isShowingRestore: Bool { !restore.isHidden }
}
#endif
