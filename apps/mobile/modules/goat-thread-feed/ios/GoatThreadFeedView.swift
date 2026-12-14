import ExpoModulesCore
import UIKit

/// The native thread / GOAT Bot feed: every row is a native cell; React Native only sends row batches
/// and receives typed events.
final class GoatThreadFeedView: ExpoView, UICollectionViewDelegate, FeedCellHost {
  let onHistoryEdge = EventDispatcher()
  private var historyMode = "none"
  private var earlierArmed = true
  private var draggingHistory = false
  private var reportedHistory: (ExactRowID, CGFloat, Bool)?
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

  private(set) var model = FeedModel()
  let collectionView: FeedCollectionView
  private var dataSource: UICollectionViewDiffableDataSource<Int, ExactRowID>!
  private let decodeQueue = DispatchQueue(label: "si.goat.thread-feed.decode", qos: .userInitiated)
  private let pipelineLock = NSLock()
  /// Latched terminal pipeline failure: once tripped by a poison, unexpected bridge throw, or commit
  /// divergence, never silently spawn a fresh revision-0 backend while the view holds earlier rows.
  private var pipelineFailureCode: String?
  private var backend: (any FeedReducerBackend)?
  private(set) var anchor = PinnedTailAnchor()
  let webViews = FeedWebViewPool()
  private(set) var theme = FeedTheme.fallback
  private var markdownCaches: [ExactRowID: MarkdownCache] = [:]
  /// Local collapse state until React Native echoes it back through `updateItem`.
  private var collapsedOverrides: [ExactRowID: Bool] = [:]
  private var programmaticScroll = false
  private var insetTop: CGFloat = 0
  private var insetBottom: CGFloat = 0
  /// Side padding of the content column; each cell keeps its own gutter inside it.
  private let sideInsets = FeedSideInsets()
  private var lastVisibleRange: (ExactRowID?, ExactRowID?)?
  private var lastThemeJson: String?
  private var observers: [NSObjectProtocol] = []

  required init(appContext: AppContext? = nil) {
    collectionView = FeedCollectionView(frame: .zero, collectionViewLayout: Self.makeLayout(sideInsets))
    super.init(appContext: appContext)
    // Cells measure themselves after they appear; a pinned feed follows every content size change.
    collectionView.onContentSizeChange = { [weak self] in self?.contentSizeChanged() }
    collectionView.backgroundColor = .clear
    collectionView.contentInsetAdjustmentBehavior = .never
    collectionView.keyboardDismissMode = .none
    collectionView.alwaysBounceVertical = true
    collectionView.delegate = self
    addSubview(collectionView)
    for kind in FeedKind.allCases {
      collectionView.register(feedCellClass(kind), forCellWithReuseIdentifier: kind.rawValue)
    }
    dataSource = UICollectionViewDiffableDataSource<Int, ExactRowID>(collectionView: collectionView) { [weak self] view, indexPath, id in
      guard let self, let row = self.model.row(exactId: id),
            let cell = view.dequeueReusableCell(withReuseIdentifier: row.kind.rawValue, for: indexPath) as? FeedCell else {
        return UICollectionViewCell()
      }
      cell.configure(row, theme: self.theme, host: self)
      return cell
    }
    var snapshot = NSDiffableDataSourceSnapshot<Int, ExactRowID>()
    snapshot.appendSections([0])
    dataSource.apply(snapshot, animatingDifferences: false)
    webViews.onEvicted = { [weak self] rowId in self?.webViewEvicted(rowId) }
    webViews.onMessage = { [weak self] rowId, data in self?.emit("onWebViewMessage", ["rowId": rowId, "data": data]) }
    webViews.onOpenLink = { [weak self] rowId, url in self?.emit("onOpenLink", ["rowId": rowId, "url": url]) }
    let tap = UITapGestureRecognizer(target: self, action: #selector(backgroundTapped(_:)))
    tap.cancelsTouchesInView = false
    collectionView.addGestureRecognizer(tap)
    observePressure()
  }

  deinit { observers.forEach(NotificationCenter.default.removeObserver) }

  private static func makeLayout(_ insets: FeedSideInsets) -> UICollectionViewLayout {
    UICollectionViewCompositionalLayout { _, _ in
      let size = NSCollectionLayoutSize(widthDimension: .fractionalWidth(1), heightDimension: .estimated(64))
      let item = NSCollectionLayoutItem(layoutSize: size)
      let group = NSCollectionLayoutGroup.vertical(layoutSize: size, subitems: [item])
      let section = NSCollectionLayoutSection(group: group)
      section.contentInsets = NSDirectionalEdgeInsets(top: 0, leading: insets.extraLeft, bottom: 0, trailing: insets.extraRight)
      return section
    }
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    if collectionView.frame != bounds {
      collectionView.frame = bounds
      followTailIfPinned()
    }
  }

  override func traitCollectionDidChange(_ previousTraitCollection: UITraitCollection?) {
    super.traitCollectionDidChange(previousTraitCollection)
    if previousTraitCollection?.preferredContentSizeCategory != traitCollection.preferredContentSizeCategory {
      collectionView.collectionViewLayout.invalidateLayout()
    }
  }

  // MARK: Props

  func setThemeJson(_ json: String) {
    // Parent re-renders pass the same theme again; only a real change reconfigures every cell.
    guard json != lastThemeJson, let next = FeedTheme.decode(json) else { return }
    lastThemeJson = json
    theme = next
    webViews.theme = next
    backgroundColor = next.color("canvas")
    var snapshot = dataSource.snapshot()
    snapshot.reconfigureItems(snapshot.itemIdentifiers)
    dataSource.apply(snapshot, animatingDifferences: false)
  }

  func setContentInsets(top: CGFloat? = nil, bottom: CGFloat? = nil) {
    if let top { insetTop = top }
    if let bottom { insetBottom = bottom }
    collectionView.contentInset = UIEdgeInsets(top: insetTop, left: 0, bottom: insetBottom, right: 0)
    collectionView.verticalScrollIndicatorInsets = collectionView.contentInset
    let result = anchor.insetChanged(contentHeight: collectionView.contentSize.height, viewport: viewportHeight)
    if let target = result.target { scrollTo(anchorOffset: target, animated: false) }
    if let event = result.emit { emitScroll(event) }
  }

  /// Total side padding of the content column in points (the default 16 is the cells' own gutter).
  func setContentPadding(left: CGFloat? = nil, right: CGFloat? = nil) {
    let changed = sideInsets.update(left: left, right: right)
    guard changed else { return }
    collectionView.collectionViewLayout.invalidateLayout()
    collectionView.layoutIfNeeded()
    followTailIfPinned()
  }

  func setKeyboardDismissMode(_ mode: String) {
    collectionView.keyboardDismissMode = mode == "interactive" ? .interactive : mode == "onDrag" ? .onDrag : .none
  }

  func setKeyboardLiftMode(_ mode: String) {
    anchor.liftMode = KeyboardLiftMode(rawValue: mode) ?? .whenAtEnd
  }

  // MARK: Batches

  private func latchedFailureCode() -> String? {
    pipelineLock.lock()
    defer { pipelineLock.unlock() }
    return pipelineFailureCode
  }

  private func latchPipelineFailure(code: String = "ERR_FEED_APPLY") {
    pipelineLock.lock()
    if pipelineFailureCode == nil {
      pipelineFailureCode = code
    }
    pipelineLock.unlock()
  }

  /// Lazily creates the per-view Rust reducer backend on `decodeQueue` (never at init, never recreated after terminal failure).
  private func acquireBackend() throws -> any FeedReducerBackend {
    if let existing = backend { return existing }
    guard let created = FeedReducerRegistry.shared.makeBackend() else {
      throw FeedBackendError.unavailable
    }
    backend = created
    return created
  }

  /// Reduces a legacy JSON batch off the main thread in Rust, then commits precomputed commands on main.
  func applyRowBatch(
    _ json: String,
    resolve: @escaping ([String: Any]) -> Void,
    reject: @escaping (String, String) -> Void
  ) {
    enqueueBatch(resolve: resolve, reject: reject) { backend in
      try backend.applyBatchJson(json)
    }
  }

  /// Reduces a structured batch dictionary off the main thread in Rust (zero JSON.stringify), then commits on main.
  func applyRowBatch(
    _ structured: [String: Any],
    resolve: @escaping ([String: Any]) -> Void,
    reject: @escaping (String, String) -> Void
  ) {
    enqueueBatch(resolve: resolve, reject: reject) { backend in
      try backend.applyBatchStructured(structured)
    }
  }

  /// Legacy completion overload kept for tests.
  func applyRowBatch(_ json: String, completion: @escaping ([String: Any]) -> Void) {
    applyRowBatch(
      json,
      resolve: completion,
      reject: { [weak self] _, _ in
        let rev = self?.model.revision ?? 0
        completion(["accepted": false, "revision": rev, "reason": FeedRejection.invalid.rawValue, "opIndex": -1])
      }
    )
  }

  private func enqueueBatch(
    resolve: @escaping ([String: Any]) -> Void,
    reject: @escaping (String, String) -> Void,
    reduce: @escaping (any FeedReducerBackend) throws -> FeedBackendOutcome
  ) {
    let settleLock = NSLock()
    var settled = false
    let finishResolve: ([String: Any]) -> Void = { result in
      settleLock.lock()
      let shouldRun = !settled
      settled = true
      settleLock.unlock()
      if shouldRun { resolve(result) }
    }
    let finishReject: (String, String) -> Void = { code, message in
      settleLock.lock()
      let shouldRun = !settled
      settled = true
      settleLock.unlock()
      if shouldRun { reject(code, message) }
    }

    if let failedCode = latchedFailureCode() {
      finishReject(failedCode, "GoatThreadFeed pipeline failed; remount required")
      return
    }

    decodeQueue.async { [weak self] in
      guard let self else {
        finishReject("ERR_FEED_GONE", "GoatThreadFeed view was released")
        return
      }
      if let failedCode = self.latchedFailureCode() {
        self.backend = nil
        finishReject(failedCode, "GoatThreadFeed pipeline failed; remount required")
        return
      }
      let outcome: FeedBackendOutcome
      do {
        let reducer = try self.acquireBackend()
        outcome = try reduce(reducer)
      } catch let error as FeedBackendError {
        if case .poisoned = error {
          self.backend = nil
          self.latchPipelineFailure(code: error.code)
        }
        finishReject(error.code, "GoatThreadFeed reduce failed: \(error)")
        return
      } catch {
        self.backend = nil
        self.latchPipelineFailure(code: "ERR_FEED_APPLY")
        finishReject("ERR_FEED_APPLY", "GoatThreadFeed reduce failed: \(error)")
        return
      }

      DispatchQueue.main.async { [weak self] in
        guard let self else {
          finishReject("ERR_FEED_GONE", "GoatThreadFeed view was released")
          return
        }
        if let failedCode = self.latchedFailureCode() {
          finishReject(failedCode, "GoatThreadFeed pipeline failed before commit")
          return
        }
        switch outcome {
        case .rejected(let revision, let reason, let opIndex):
          finishResolve(["accepted": false, "revision": revision, "reason": reason.rawValue, "opIndex": opIndex])
        case .applied(let delta):
          guard self.commitAndUpdate(delta) else {
            self.latchPipelineFailure(code: "ERR_FEED_APPLY")
            finishReject("ERR_FEED_APPLY", "GoatThreadFeed view mirror diverged from reducer")
            return
          }
          finishResolve(["accepted": true, "revision": delta.revision])
        }
      }
    }
  }

  /// Synchronous main-thread helper for isolated UI tests (`ViewTests.swift`).
  @discardableResult
  func apply(_ decoded: JSONValue?) -> [String: Any] {
    guard let decoded, latchedFailureCode() == nil else {
      return ["accepted": false, "revision": model.revision, "reason": FeedRejection.invalid.rawValue, "opIndex": -1]
    }
    let outcome: FeedBackendOutcome
    do {
      let reducer = try acquireBackend()
      guard let jsonData = try? JSONSerialization.data(withJSONObject: decoded.toFoundation(), options: [.fragmentsAllowed]),
            let rawJson = String(data: jsonData, encoding: .utf8) else {
        return ["accepted": false, "revision": model.revision, "reason": FeedRejection.invalid.rawValue, "opIndex": -1]
      }
      outcome = try reducer.applyBatchJson(rawJson)
    } catch {
      return ["accepted": false, "revision": model.revision, "reason": FeedRejection.invalid.rawValue, "opIndex": -1]
    }
    switch outcome {
    case .rejected(let revision, let reason, let opIndex):
      return ["accepted": false, "revision": revision, "reason": reason.rawValue, "opIndex": opIndex]
    case .applied(let delta):
      guard commitAndUpdate(delta) else {
        latchPipelineFailure(code: "ERR_FEED_APPLY")
        return ["accepted": false, "revision": model.revision, "reason": FeedRejection.revisionGap.rawValue, "opIndex": -1]
      }
      return ["accepted": true, "revision": delta.revision]
    }
  }

  private func commitAndUpdate(_ delta: FeedAppliedDelta) -> Bool {
    let commands = delta.commands
    let held = (commands.structural && commands.prepended && !anchor.pinned) ? visibleAnchor() : nil
    guard model.commit(delta) else { return false }
    update(with: delta, held: held)
    return true
  }

  private func update(with delta: FeedAppliedDelta, held: (id: String, top: CGFloat)?) {
    let diff = delta.diff
    let commands = delta.commands
    var snapshot = dataSource.snapshot()
    if commands.reset {
      for id in commands.resetForgottenIds { forgetRow(id) }
      markdownCaches.removeAll()
      collapsedOverrides.removeAll()
      let newIds = model.rows.map { ExactRowID($0.id) }
      let changedKindSet = Set(commands.resetKindChangedIds.map(ExactRowID.init))
      let keptSet = Set(snapshot.itemIdentifiers).intersection(newIds)
      snapshot = NSDiffableDataSourceSnapshot<Int, ExactRowID>()
      snapshot.appendSections([0])
      snapshot.appendItems(newIds)
      let reconfigured = Array(keptSet.subtracting(changedKindSet))
      let reloaded = Array(keptSet.intersection(changedKindSet))
      if !reconfigured.isEmpty { snapshot.reconfigureItems(reconfigured) }
      if !reloaded.isEmpty { snapshot.reloadItems(reloaded) }
    } else if commands.structural {
      diff.removed.forEach(forgetRow)
      diff.reloaded.forEach(forgetRow)
      if !(diff.removed.isEmpty && diff.inserted.isEmpty && diff.reloaded.isEmpty) {
        snapshot = NSDiffableDataSourceSnapshot<Int, ExactRowID>()
        snapshot.appendSections([0])
        snapshot.appendItems(model.rows.map { ExactRowID($0.id) })
      }
      if !diff.reloaded.isEmpty { snapshot.reloadItems(diff.reloaded.map(ExactRowID.init)) }
      if !diff.updated.isEmpty {
        for id in diff.updated {
          let key = ExactRowID(id)
          markdownCaches[key] = nil
          collapsedOverrides[key] = nil
        }
        snapshot.reconfigureItems(diff.updated.map(ExactRowID.init))
      }
    } else if !diff.updated.isEmpty {
      for id in diff.updated {
        let key = ExactRowID(id)
        markdownCaches[key] = nil
        collapsedOverrides[key] = nil
      }
      snapshot.reconfigureItems(diff.updated.map(ExactRowID.init))
    }

    let applySnapshot = commands.reset || commands.structural || !diff.updated.isEmpty
    if let held, let position = model.position(of: held.id) {
      CATransaction.begin()
      CATransaction.setDisableActions(true)
      programmaticScroll = true
      dataSource.apply(snapshot, animatingDifferences: false)
      restore(position: position, top: held.top)
      programmaticScroll = false
      CATransaction.commit()
    } else if applySnapshot {
      dataSource.apply(snapshot, animatingDifferences: false)
    }
    if !commands.textUpdates.isEmpty { updateTextInPlace(commands.textUpdates) }
    if commands.changesContentSize { followTailIfPinned() }
    emitVisibleRange()
  }

  /// Streaming: the visible cell takes the new text itself; only that item's height is measured again.
  private func updateTextInPlace(_ updates: [FeedTextLaneUpdate]) {
    let context = UICollectionViewLayoutInvalidationContext()
    var invalidated: [IndexPath] = []
    for update in updates {
      let key = ExactRowID(update.id)
      guard let row = model.row(exactId: key),
            let indexPath = dataSource.indexPath(for: key) else { continue }
      if let cell = collectionView.cellForItem(at: indexPath) as? FeedCell {
        cell.updateText(row, lane: update.lane)
      }
      invalidated.append(indexPath)
    }
    guard !invalidated.isEmpty else { return }
    context.invalidateItems(at: invalidated)
    collectionView.collectionViewLayout.invalidateLayout(with: context)
  }

  private func forgetRow(_ id: String) {
    let key = ExactRowID(id)
    markdownCaches[key] = nil
    collapsedOverrides[key] = nil
    webViews.remove(id)
  }

  // MARK: Scrolling

  private func visibleAnchor() -> (id: String, top: CGFloat)? {
    let y = collectionView.contentOffset.y
    for path in collectionView.indexPathsForVisibleItems.sorted() {
      guard let frame = collectionView.layoutAttributesForItem(at: path)?.frame,
            frame.maxY > y + insetTop, let id = dataSource.itemIdentifier(for: path) else { continue }
      return (id.raw, frame.minY - y)
    }
    return nil
  }

  private func restore(position: Int, top: CGFloat) {
    let path = IndexPath(item: position, section: 0)
    // The first pass moves to estimated frames. The next observes measured cells.
    for _ in 0..<3 {
      collectionView.layoutIfNeeded()
      guard let frame = collectionView.layoutAttributesForItem(at: path)?.frame else { break }
      let y = frame.minY - top
      if abs(collectionView.contentOffset.y - y) < 0.5 { break }
      collectionView.contentOffset.y = y
    }
    collectionView.layoutIfNeeded()
  }

  private var viewportHeight: Double { Double(collectionView.bounds.height - insetTop - insetBottom) }

  private var following = false

  private func contentSizeChanged() {
    guard anchor.pinned, !following, collectionView.bounds.height > 0 else { return }
    following = true
    defer { following = false }
    if let target = anchor.contentChanged(contentHeight: Double(collectionView.contentSize.height), viewport: viewportHeight) {
      scrollTo(anchorOffset: target, animated: false)
    }
  }

  private func followTailIfPinned() {
    guard anchor.pinned, collectionView.bounds.height > 0 else { return }
    collectionView.layoutIfNeeded()
    if let target = anchor.contentChanged(contentHeight: Double(collectionView.contentSize.height), viewport: viewportHeight) {
      scrollTo(anchorOffset: target, animated: false)
    }
  }

  private func scrollTo(anchorOffset: Double, animated: Bool) {
    let y = CGFloat(anchorOffset) - insetTop
    guard abs(collectionView.contentOffset.y - y) > 0.5 else { return }
    programmaticScroll = true
    collectionView.setContentOffset(CGPoint(x: 0, y: y), animated: animated)
    programmaticScroll = false
  }

  func scrollToBottom(animated: Bool) {
    collectionView.layoutIfNeeded()
    // Re-arms the pin even after the user scrolled away, so the next streamed rows are followed.
    let result = anchor.repin(contentHeight: Double(collectionView.contentSize.height), viewport: viewportHeight)
    if let target = result.target { scrollTo(anchorOffset: target, animated: animated) }
    if let event = result.emit { emitScroll(event) }
  }

  func setHistoryMode(_ mode: String) {
    guard historyMode != mode else { return }
    historyMode = mode
    reportedHistory = nil
    if mode == "refresh" || mode == "refreshing" {
      if collectionView.refreshControl == nil {
        let refresh = UIRefreshControl()
        refresh.addAction(UIAction { [weak self] _ in self?.reportHistory(action: "refresh") }, for: .valueChanged)
        collectionView.refreshControl = refresh
      }
      if mode == "refresh" { collectionView.refreshControl?.endRefreshing() }
    } else {
      collectionView.refreshControl = nil
    }
    reportHistory()
  }

  func prepareForHistory() -> [String: Any] {
    guard let held = visibleAnchor() else { return [:] }
    earlierArmed = false
    if let event = anchor.unpin() { emitScroll(event) }
    return ["rowId": held.id, "top": held.top]
  }

  private func reportHistory(action: String = "position") {
    guard historyMode != "none", let held = visibleAnchor() else { return }
    let distance = collectionView.contentOffset.y + insetTop
    if distance > 160 { earlierArmed = true }
    let atStart = distance <= 1
    let exactId = ExactRowID(held.id)
    if action == "position", let last = reportedHistory, last == (exactId, held.top, atStart) { return }
    reportedHistory = (exactId, held.top, atStart)
    onHistoryEdge(["rowId": held.id, "top": held.top, "atStart": atStart, "action": action])
  }

  func scrollViewWillBeginDragging(_ scrollView: UIScrollView) { draggingHistory = true }

  private func finishHistoryDrag() {
    guard draggingHistory else { return }
    draggingHistory = false
    if historyMode == "earlier", earlierArmed, !anchor.pinned,
       collectionView.contentOffset.y + insetTop <= 80,
       collectionView.contentSize.height > viewportHeight + 40 {
      earlierArmed = false
      reportHistory(action: "earlier")
    }
  }

  func scrollViewDidScroll(_ scrollView: UIScrollView) {
    if scrollView.contentOffset.y + insetTop > 160 { earlierArmed = true }
    // Self-sizing and our own offset changes move contentOffset too; only a finger may unpin.
    let user = !programmaticScroll && (scrollView.isDragging || scrollView.isDecelerating)
    let event = anchor.scrolled(offset: Double(scrollView.contentOffset.y + insetTop),
                                contentHeight: Double(scrollView.contentSize.height), viewport: viewportHeight, user: user)
    if let event { emitScroll(event) }
  }

  func scrollViewDidEndDecelerating(_ scrollView: UIScrollView) { finishHistoryDrag(); emitVisibleRange() }

  func scrollViewDidEndDragging(_ scrollView: UIScrollView, willDecelerate decelerate: Bool) {
    if !decelerate { finishHistoryDrag(); emitVisibleRange() }
  }

  func scrollViewDidEndScrollingAnimation(_ scrollView: UIScrollView) { emitVisibleRange() }

  /// Jump to a row (a linked message, an unread divider): the pin releases so streaming leaves the reader there.
  /// False for an unknown row.
  @discardableResult
  func scrollToRow(_ rowId: String, position: String, animated: Bool) -> Bool {
    guard let indexPath = dataSource.indexPath(for: ExactRowID(rowId)) else { return false }
    draggingHistory = false
    if let event = anchor.unpin() { emitScroll(event) }
    collectionView.layoutIfNeeded()
    let placement: UICollectionView.ScrollPosition =
      position == "center" ? .centeredVertically : position == "bottom" ? .bottom : .top
    programmaticScroll = true
    collectionView.scrollToItem(at: indexPath, at: placement, animated: animated)
    programmaticScroll = false
    if !animated {
      collectionView.layoutIfNeeded()
      emitVisibleRange()
    }
    return true
  }

  /// First and last rows at least partly inside the viewport; sent only when they change.
  private func emitVisibleRange() {
    reportHistory()
    let top = collectionView.contentOffset.y + insetTop
    let bottom = collectionView.contentOffset.y + collectionView.bounds.height - insetBottom
    let ids = collectionView.indexPathsForVisibleItems
      .filter { indexPath in
        guard let frame = collectionView.layoutAttributesForItem(at: indexPath)?.frame else { return false }
        return min(frame.maxY, bottom) - max(frame.minY, top) > 1
      }
      .sorted()
      .compactMap { dataSource.itemIdentifier(for: $0) }
    let range = (ids.first, ids.last)
    if let last = lastVisibleRange, last.0 == range.0, last.1 == range.1 { return }
    lastVisibleRange = range
    onVisibleRangeChange(["firstRowId": ids.first?.raw ?? NSNull(), "lastRowId": ids.last?.raw ?? NSNull()])
  }

  @objc private func backgroundTapped(_ recognizer: UITapGestureRecognizer) {
    handleBackgroundTap(at: recognizer.location(in: collectionView))
  }

  /// A tap that lands on no row (empty space above, between or below rows), e.g. to dismiss the keyboard.
  func handleBackgroundTap(at point: CGPoint) {
    if collectionView.indexPathForItem(at: point) == nil { onBackgroundTap([:]) }
  }

  private func emitScroll(_ event: ScrollPositionEvent) {
    onScrollPositionChange(["pinned": event.pinned, "nearBottom": event.nearBottom])
  }

  // MARK: WebViews

  private func observePressure() {
    let center = NotificationCenter.default
    let pairs: [(Notification.Name, WebViewPressure)] = [
      (UIApplication.didReceiveMemoryWarningNotification, .memoryWarning),
      (UIApplication.didEnterBackgroundNotification, .background),
      (UIApplication.willEnterForegroundNotification, .normal),
    ]
    for (name, pressure) in pairs {
      observers.append(center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
        self?.webViews.setPressure(pressure)
      })
    }
  }

  private func webViewEvicted(_ rowId: String) {
    guard let indexPath = dataSource.indexPath(for: ExactRowID(rowId)),
          let cell = collectionView.cellForItem(at: indexPath) as? FeedWebViewCell else { return }
    cell.showRestore()
  }

  func evaluateInWebView(rowId: String, script: String, completion: @escaping (Bool) -> Void) {
    webViews.evaluate(rowId, script: script, completion: completion)
  }

  // MARK: FeedCellHost

  func emit(_ event: String, _ payload: [String: Any]) {
    switch event {
    case "onApprovalDecision": onApprovalDecision(payload)
    case "onSteer": onSteer(payload)
    case "onOpenThread": onOpenThread(payload)
    case "onOpenArtifact": onOpenArtifact(payload)
    case "onUseArtifactTemplate": onUseArtifactTemplate(payload)
    case "onOpenFileLink": onOpenFileLink(payload)
    case "onOpenLink": onOpenLink(payload)
    case "onOpenMedia": onOpenMedia(payload)
    case "onOpenTurnDiff": onOpenTurnDiff(payload)
    case "onCopyCode": onCopyCode(payload)
    case "onToggleRow": onToggleRow(payload)
    case "onWebViewMessage": onWebViewMessage(payload)
    case "onRowAction": onRowAction(payload)
    default: break
    }
  }

  func isCollapsed(_ row: FeedRow) -> Bool {
    collapsedOverrides[ExactRowID(row.id)] ?? (row.fields["collapsed"]?.bool ?? (row.kind == .tool || row.kind == .reasoning))
  }

  func toggle(row: FeedRow, collapsed: Bool) {
    let key = ExactRowID(row.id)
    collapsedOverrides[key] = collapsed
    var snapshot = dataSource.snapshot()
    snapshot.reconfigureItems([key])
    dataSource.apply(snapshot, animatingDifferences: false)
    emit("onToggleRow", ["rowId": row.id, "collapsed": collapsed])
  }

  func markdown(rowId: String, text: String) -> (blocks: [MarkdownBlock], unchangedPrefix: Int) {
    let key = ExactRowID(rowId)
    let blocks = markdownCaches[key, default: MarkdownCache()].update(text)
    return (blocks, markdownCaches[key]?.unchangedPrefix ?? 0)
  }
}

/// Reports content size changes (self-sizing cells settle after layout, not only on batches).
final class FeedCollectionView: UICollectionView {
  var onContentSizeChange: (() -> Void)?

  // Explicit UIKit jumps measure new cells before returning. A synchronous
  // follow from that measurement would undo the jump.
  private var jumping = false
  override func scrollToItem(at indexPath: IndexPath, at scrollPosition: UICollectionView.ScrollPosition, animated: Bool) {
    jumping = true
    defer { jumping = false }
    super.scrollToItem(at: indexPath, at: scrollPosition, animated: animated)
    if !animated { layoutIfNeeded() }
  }

  override var contentSize: CGSize {
    didSet { if !jumping && oldValue.height != contentSize.height { onContentSizeChange?() } }
  }
}

/// Extra section insets beyond the cells' own 16 pt gutter; a class so the layout's section provider reads updates.
final class FeedSideInsets {
  static let cellGutter: CGFloat = 16
  private(set) var extraLeft: CGFloat = 0
  private(set) var extraRight: CGFloat = 0

  /// Total side padding in points; returns whether anything changed.
  func update(left: CGFloat?, right: CGFloat?) -> Bool {
    let nextLeft = left.map { max(0, $0 - Self.cellGutter) } ?? extraLeft
    let nextRight = right.map { max(0, $0 - Self.cellGutter) } ?? extraRight
    defer { extraLeft = nextLeft; extraRight = nextRight }
    return nextLeft != extraLeft || nextRight != extraRight
  }
}
