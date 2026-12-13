import ExpoModulesCore
import UIKit

/// The native thread / GOAT Bot feed: every row is a native cell; React Native only sends row batches
/// and receives typed events.
final class GoatThreadFeedView: ExpoView, UICollectionViewDelegate, FeedCellHost {
  let onHistoryEdge = EventDispatcher()
  private var historyMode = "none"
  private var earlierArmed = true
  private var draggingHistory = false
  private var reportedHistory: (String, CGFloat, Bool)?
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
  private var dataSource: UICollectionViewDiffableDataSource<Int, String>!
  private let decodeQueue = DispatchQueue(label: "si.goat.thread-feed.decode", qos: .userInitiated)
  private(set) var anchor = PinnedTailAnchor()
  let webViews = FeedWebViewPool()
  private(set) var theme = FeedTheme.fallback
  private var markdownCaches: [String: MarkdownCache] = [:]
  /// Local collapse state until React Native echoes it back through `updateItem`.
  private var collapsedOverrides: [String: Bool] = [:]
  private var programmaticScroll = false
  private var insetTop: CGFloat = 0
  private var insetBottom: CGFloat = 0
  /// Side padding of the content column; each cell keeps its own gutter inside it.
  private let sideInsets = FeedSideInsets()
  private var lastVisibleRange: (String?, String?)?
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
    dataSource = UICollectionViewDiffableDataSource<Int, String>(collectionView: collectionView) { [weak self] view, indexPath, id in
      guard let self, let row = self.model.row(id: id),
            let cell = view.dequeueReusableCell(withReuseIdentifier: row.kind.rawValue, for: indexPath) as? FeedCell else {
        return UICollectionViewCell()
      }
      cell.configure(row, theme: self.theme, host: self)
      return cell
    }
    var snapshot = NSDiffableDataSourceSnapshot<Int, String>()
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

  /// Parses off the main thread, then applies on main; the completion gets the native result.
  func applyRowBatch(_ json: String, completion: @escaping ([String: Any]) -> Void) {
    decodeQueue.async {
      let decoded = JSONValue.parse(Data(json.utf8))
      DispatchQueue.main.async { completion(self.apply(decoded)) }
    }
  }

  /// Main thread: applies one decoded batch to the model and the list.
  @discardableResult
  func apply(_ decoded: JSONValue?) -> [String: Any] {
    guard let decoded else {
      return ["accepted": false, "revision": model.revision, "reason": FeedRejection.invalid.rawValue, "opIndex": -1]
    }
    // Copy-on-write: holds the pre-batch rows only so a reset can tell which kept ids changed kind.
    let previous = model.rows
    switch model.apply(decoded) {
    case .rejected(let revision, let reason, let opIndex):
      return ["accepted": false, "revision": revision, "reason": reason.rawValue, "opIndex": opIndex]
    case .applied(let revision, let diff):
      update(with: diff, previous: previous)
      return ["accepted": true, "revision": revision]
    }
  }

  private func update(with diff: FeedDiff, previous: [FeedRow]) {
    var snapshot = dataSource.snapshot()
    var structural = false
    if diff.reset {
      let ids = model.rows.map(\.id)
      let kept = Set(snapshot.itemIdentifiers).intersection(ids)
      let gone = Set(snapshot.itemIdentifiers).subtracting(ids)
      gone.forEach(forgetRow)
      kept.forEach { markdownCaches[$0] = nil; collapsedOverrides[$0] = nil }
      snapshot = NSDiffableDataSourceSnapshot<Int, String>()
      snapshot.appendSections([0])
      snapshot.appendItems(ids)
      // Same id and kind: keep the cell and configure it again. A new kind needs a new cell class, which
      // only a reload dequeues (reconfiguring would hand the new row to the old class).
      let oldKinds = Dictionary(previous.map { ($0.id, $0.kind) }, uniquingKeysWith: { first, _ in first })
      let changedKind = kept.filter { id in oldKinds[id] != model.row(id: id)?.kind }
      changedKind.forEach(forgetRow)
      snapshot.reconfigureItems(Array(kept.subtracting(changedKind)))
      snapshot.reloadItems(Array(changedKind))
      structural = true
    } else {
      diff.removed.forEach(forgetRow)
      diff.reloaded.forEach(forgetRow)
      if !(diff.removed.isEmpty && diff.inserted.isEmpty && diff.reloaded.isEmpty) {
        // The list takes the model's order in one O(rows) step and the data source diffs it: inserting row by row
        // cost O(rows x inserts) on the main thread, which a catch-up batch after a return from the background hit.
        snapshot = NSDiffableDataSourceSnapshot<Int, String>()
        snapshot.appendSections([0])
        snapshot.appendItems(model.rows.map(\.id))
      }
      // A reloaded row (removed and inserted again in the batch) keeps its identifier: reload it so a fresh cell
      // (of the row's possibly new kind) shows the new row.
      if !diff.reloaded.isEmpty { snapshot.reloadItems(diff.reloaded) }
      if !diff.updated.isEmpty {
        diff.updated.forEach { markdownCaches[$0] = nil; collapsedOverrides[$0] = nil }
        snapshot.reconfigureItems(diff.updated)
      }
      structural = !(diff.removed.isEmpty && diff.reloaded.isEmpty && diff.inserted.isEmpty && diff.updated.isEmpty)
    }
    let prepending = structural && !anchor.pinned && (previous.first.flatMap { model.position(of: $0.id) } ?? 0) > 0
    let held = prepending ? visibleAnchor() : nil
    if let held, let position = model.position(of: held.id) {
      CATransaction.begin()
      CATransaction.setDisableActions(true)
      programmaticScroll = true
      dataSource.apply(snapshot, animatingDifferences: false)
      restore(position: position, top: held.top)
      programmaticScroll = false
      CATransaction.commit()
    } else if structural {
      dataSource.apply(snapshot, animatingDifferences: false)
    }
    if !diff.text.isEmpty { updateTextInPlace(diff.text) }
    followTailIfPinned()
    emitVisibleRange()
  }

  /// Streaming: the visible cell takes the new text itself; only that item's height is measured again.
  private func updateTextInPlace(_ keys: [String]) {
    let context = UICollectionViewLayoutInvalidationContext()
    var invalidated: [IndexPath] = []
    for key in keys {
      // "id:lane": the lane is after the last colon (row ids may hold colons themselves).
      guard let colon = key.lastIndex(of: ":"), let lane = FeedLaneName(rawValue: String(key[key.index(after: colon)...])),
            let row = model.row(id: String(key[..<colon])),
            let indexPath = dataSource.indexPath(for: row.id) else { continue }
      if let cell = collectionView.cellForItem(at: indexPath) as? FeedCell {
        cell.updateText(row, lane: lane)
      }
      invalidated.append(indexPath)
    }
    guard !invalidated.isEmpty else { return }
    context.invalidateItems(at: invalidated)
    collectionView.collectionViewLayout.invalidateLayout(with: context)
  }

  private func forgetRow(_ id: String) {
    markdownCaches[id] = nil
    collapsedOverrides[id] = nil
    webViews.remove(id)
  }

  // MARK: Scrolling

  private func visibleAnchor() -> (id: String, top: CGFloat)? {
    let y = collectionView.contentOffset.y
    for path in collectionView.indexPathsForVisibleItems.sorted() {
      guard let frame = collectionView.layoutAttributesForItem(at: path)?.frame,
            frame.maxY > y + insetTop, let id = dataSource.itemIdentifier(for: path) else { continue }
      return (id, frame.minY - y)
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
    if action == "position", let last = reportedHistory, last == (held.id, held.top, atStart) { return }
    reportedHistory = (held.id, held.top, atStart)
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
    guard let indexPath = dataSource.indexPath(for: rowId) else { return false }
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
    onVisibleRangeChange(["firstRowId": ids.first ?? NSNull(), "lastRowId": ids.last ?? NSNull()])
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
    guard let indexPath = dataSource.indexPath(for: rowId),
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
    collapsedOverrides[row.id] ?? (row.fields["collapsed"]?.bool ?? (row.kind == .tool || row.kind == .reasoning))
  }

  func toggle(row: FeedRow, collapsed: Bool) {
    collapsedOverrides[row.id] = collapsed
    var snapshot = dataSource.snapshot()
    snapshot.reconfigureItems([row.id])
    dataSource.apply(snapshot, animatingDifferences: false)
    emit("onToggleRow", ["rowId": row.id, "collapsed": collapsed])
  }

  func markdown(rowId: String, text: String) -> (blocks: [MarkdownBlock], unchangedPrefix: Int) {
    let blocks = markdownCaches[rowId, default: MarkdownCache()].update(text)
    return (blocks, markdownCaches[rowId]?.unchangedPrefix ?? 0)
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
