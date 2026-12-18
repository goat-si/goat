#if canImport(UIKit)
import UIKit

/// The native thread / GOAT Bot feed: every row is a native cell; React Native only sends row batches
/// and receives typed events.
public final class GoatThreadFeedCoreView: UIView, UICollectionViewDelegate, FeedCellHost {
  public var onHistoryEdge: (([String: Any]) -> Void)?
  private var historyMode = "none"
  private var earlierArmed = true
  private var draggingHistory = false
  private var reportedHistory: (ExactRowID, CGFloat, Bool)?
  public var onApprovalDecision: (([String: Any]) -> Void)?
  public var onSteer: (([String: Any]) -> Void)?
  public var onOpenThread: (([String: Any]) -> Void)?
  public var onOpenArtifact: (([String: Any]) -> Void)?
  public var onUseArtifactTemplate: (([String: Any]) -> Void)?
  public var onOpenFileLink: (([String: Any]) -> Void)?
  public var onOpenLink: (([String: Any]) -> Void)?
  public var onOpenMedia: (([String: Any]) -> Void)?
  public var onOpenTurnDiff: (([String: Any]) -> Void)?
  public var onCopyCode: (([String: Any]) -> Void)?
  public var onToggleRow: (([String: Any]) -> Void)?
  public var onWebViewMessage: (([String: Any]) -> Void)?
  public var onScrollPositionChange: (([String: Any]) -> Void)?
  public var onVisibleRangeChange: (([String: Any]) -> Void)?
  public var onBackgroundTap: (([String: Any]) -> Void)?
  public var onRowAction: (([String: Any]) -> Void)?

  private(set) var model = FeedModel()
  let collectionView: FeedCollectionView
  private let feedLayout: FeedCollectionViewLayout
  private var dataSource: UICollectionViewDiffableDataSource<Int, ExactRowID>!
  /// Always clean (no sticky reconfigure/reload marks); local copies carry transient reconfigure/reload flags.
  private var baseSnapshot = NSDiffableDataSourceSnapshot<Int, ExactRowID>()
  private let decodeQueue = DispatchQueue(label: "si.goat.thread-feed.decode", qos: .userInitiated)
  private let pipelineLock = NSLock()
  /// Latched terminal pipeline failure: once tripped by a poison, unexpected bridge throw, or commit
  /// divergence, never silently spawn a fresh revision-0 backend while the view holds earlier rows.
  private var pipelineFailureCode: String?
  private var backend: (any FeedReducerBackend)?
  private(set) var anchor = PinnedTailAnchor()
  let webViews = FeedWebViewPool()
  public static let maxMarkdownCaches = 128

  let renderCache = FeedMarkdownRenderCache(capacity: 128)
  private(set) var theme = FeedTheme.fallback
  private var markdownCaches: [ExactRowID: MarkdownCache] = [:]
  private var markdownCacheOrder: [ExactRowID] = []
  /// Off-screen rows whose text grew while unmounted; re-measured lazily on display or flushed on scrollToBottom.
  private var staleOffscreenRows: Set<ExactRowID> = []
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

  public override init(frame: CGRect = .zero) {
    feedLayout = FeedCollectionViewLayout(sideInsets: sideInsets)
    collectionView = FeedCollectionView(frame: .zero, collectionViewLayout: feedLayout)
    super.init(frame: frame)
    // Cells measure themselves after they appear; a pinned feed follows every content size change.
    collectionView.onContentSizeChange = { [weak self] in self?.contentSizeChanged() }
    collectionView.backgroundColor = .clear
    collectionView.contentInsetAdjustmentBehavior = .never
    collectionView.keyboardDismissMode = .none
    collectionView.alwaysBounceVertical = true
    // A chat keeps the reader's place. A tap near the transparent thread header lands on the status bar, and
    // UIKit's status-bar scroll-to-top would throw a long thread or GOAT Bot chat to its oldest row (IMG_3454).
    collectionView.scrollsToTop = false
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
      self.staleOffscreenRows.remove(id)
      cell.configure(row, theme: self.theme, host: self)
      return cell
    }
    feedLayout.itemIdProvider = { [weak self] item in
      self?.dataSource.itemIdentifier(for: IndexPath(item: item, section: 0))
    }
    feedLayout.onInitialPinnedSnap = { [weak self] targetY in
      guard let self, self.anchor.pinned else { return }
      self.programmaticScroll = true
      self.collectionView.contentOffset.y = targetY
      self.programmaticScroll = false
    }
    baseSnapshot = NSDiffableDataSourceSnapshot<Int, ExactRowID>()
    baseSnapshot.appendSections([0])
    dataSource.apply(baseSnapshot, animatingDifferences: false)
    webViews.onEvicted = { [weak self] rowId in self?.webViewEvicted(rowId) }
    webViews.onMessage = { [weak self] rowId, data in self?.emit("onWebViewMessage", ["rowId": rowId, "data": data]) }
    webViews.onOpenLink = { [weak self] rowId, url in self?.emit("onOpenLink", ["rowId": rowId, "url": url]) }
    let tap = UITapGestureRecognizer(target: self, action: #selector(backgroundTapped(_:)))
    tap.cancelsTouchesInView = false
    collectionView.addGestureRecognizer(tap)
    observePressure()
  }

  @available(*, unavailable)
  public required init?(coder: NSCoder) {
    fatalError("init(coder:) is unused")
  }

  deinit {
    observers.forEach(NotificationCenter.default.removeObserver)
    let pool = webViews
    let tearDownPool = {
      pool.onEvicted = nil
      pool.onMessage = nil
      pool.onOpenLink = nil
      pool.setPressure(.background)
    }
    if Thread.isMainThread {
      tearDownPool()
    } else {
      DispatchQueue.main.async(execute: tearDownPool)
    }
  }

  public var markdownCacheCountForTesting: Int { markdownCaches.count }
  public var layoutCachedHeightCountForTesting: Int { feedLayout.cachedHeightCount }

  private func storeMarkdownCache(_ cache: MarkdownCache, for key: ExactRowID) {
    let isNew = markdownCaches[key] == nil
    markdownCaches[key] = cache
    if let existingIdx = markdownCacheOrder.firstIndex(of: key) {
      markdownCacheOrder.remove(at: existingIdx)
    }
    markdownCacheOrder.append(key)
    if isNew {
      while markdownCaches.count > Self.maxMarkdownCaches, !markdownCacheOrder.isEmpty {
        let evicted = markdownCacheOrder.removeFirst()
        markdownCaches.removeValue(forKey: evicted)
      }
    }
  }

  private func removeMarkdownCache(for key: ExactRowID) {
    if markdownCaches.removeValue(forKey: key) != nil,
       let idx = markdownCacheOrder.firstIndex(of: key) {
      markdownCacheOrder.remove(at: idx)
    }
  }

  private func clearMarkdownCaches(keepingCapacity: Bool) {
    markdownCaches.removeAll(keepingCapacity: keepingCapacity)
    markdownCacheOrder.removeAll(keepingCapacity: keepingCapacity)
  }

  public override func layoutSubviews() {
    super.layoutSubviews()
    if collectionView.frame != bounds {
      collectionView.frame = bounds
      followTailIfPinned()
      emitVisibleRange()
    }
  }

  public override func traitCollectionDidChange(_ previousTraitCollection: UITraitCollection?) {
    super.traitCollectionDidChange(previousTraitCollection)
    if previousTraitCollection?.preferredContentSizeCategory != traitCollection.preferredContentSizeCategory {
      renderCache.removeAll()
      feedLayout.invalidateAllHeights()
      collectionView.collectionViewLayout.invalidateLayout()
    }
  }

  // MARK: Props

  public func setThemeJson(_ json: String) {
    // Parent re-renders pass the same theme again; only a real change reconfigures every cell.
    guard json != lastThemeJson, let next = FeedTheme.decode(json) else { return }
    lastThemeJson = json
    theme = next
    webViews.theme = next
    backgroundColor = next.color("canvas")
    renderCache.removeAll()
    feedLayout.invalidateAllHeights()
    var snapshot = baseSnapshot
    let allItems = snapshot.itemIdentifiers
    if !allItems.isEmpty {
      snapshot.reconfigureItems(allItems)
      dataSource.apply(snapshot, animatingDifferences: false)
    }
  }

  public func setContentInsets(top: CGFloat? = nil, bottom: CGFloat? = nil) {
    let nextTop = top ?? insetTop
    let nextBottom = bottom ?? insetBottom
    guard abs(nextTop - insetTop) > 0.01 || abs(nextBottom - insetBottom) > 0.01 else { return }
    insetTop = nextTop
    insetBottom = nextBottom
    collectionView.contentInset = UIEdgeInsets(top: insetTop, left: 0, bottom: insetBottom, right: 0)
    collectionView.verticalScrollIndicatorInsets = collectionView.contentInset
    let result = anchor.insetChanged(contentHeight: collectionView.contentSize.height, viewport: viewportHeight)
    if let target = result.target { scrollTo(anchorOffset: target, animated: false) }
    if let event = result.emit { emitScroll(event) }
  }

  /// Total side padding of the content column in points (the default 16 is the cells' own gutter).
  public func setContentPadding(left: CGFloat? = nil, right: CGFloat? = nil) {
    let changed = sideInsets.update(left: left, right: right)
    guard changed else { return }
    renderCache.removeAll()
    feedLayout.invalidateAllHeights()
    collectionView.collectionViewLayout.invalidateLayout()
    collectionView.layoutIfNeeded()
    followTailIfPinned()
  }

  public func setKeyboardDismissMode(_ mode: String) {
    let next: UIScrollView.KeyboardDismissMode = mode == "interactive" ? .interactive : mode == "onDrag" ? .onDrag : .none
    if collectionView.keyboardDismissMode != next {
      collectionView.keyboardDismissMode = next
    }
  }

  public func setKeyboardLiftMode(_ mode: String) {
    let next = KeyboardLiftMode(rawValue: mode) ?? .whenAtEnd
    if anchor.liftMode != next {
      anchor.liftMode = next
    }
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
  public func applyRowBatch(
    _ json: String,
    resolve: @escaping ([String: Any]) -> Void,
    reject: @escaping (String, String) -> Void
  ) {
    enqueueBatch(resolve: resolve, reject: reject) { backend in
      try backend.applyBatchJson(json)
    }
  }

  /// Reduces a structured batch dictionary off the main thread in Rust (zero JSON.stringify), then commits on main.
  public func applyRowBatch(
    _ structured: [String: Any],
    resolve: @escaping ([String: Any]) -> Void,
    reject: @escaping (String, String) -> Void
  ) {
    enqueueBatch(resolve: resolve, reject: reject) { backend in
      try backend.applyBatchStructured(structured)
    }
  }

  /// Legacy completion overload kept for tests.
  public func applyRowBatch(_ json: String, completion: @escaping ([String: Any]) -> Void) {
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
    let oldCount = model.rows.count
    let held = (commands.structural && commands.prepended && !anchor.pinned) ? visibleAnchor() : nil
    guard model.commit(delta) else { return false }
    update(with: delta, oldCount: oldCount, held: held)
    return true
  }

  private func isStrictSmallTailAppend(diff: FeedDiff, commands: FeedViewCommands, oldCount: Int) -> Bool {
    guard !commands.reset,
          diff.removed.isEmpty,
          diff.reloaded.isEmpty,
          !diff.inserted.isEmpty,
          diff.inserted.count <= 32,
          commands.insertedPositionsAsc.count == diff.inserted.count,
          oldCount + diff.inserted.count == model.rows.count else {
      return false
    }
    for (offset, item) in commands.insertedPositionsAsc.enumerated() {
      if item.position != oldCount + offset { return false }
    }
    return true
  }

  private func update(with delta: FeedAppliedDelta, oldCount: Int, held: (id: String, top: CGFloat)?) {
    let diff = delta.diff
    let commands = delta.commands
    let applySnapshot = commands.reset || commands.structural || !diff.updated.isEmpty

    // Advance already-initialized markdown caches BEFORE `dataSource.apply` so a row mounting
    // during a mixed structural + appendText batch never initializes from committed text and then double-appends.
    if !delta.textDeltas.isEmpty {
      advanceMarkdownCaches(from: delta.textDeltas)
    }

    if applySnapshot {
      var appliedSnapshot: NSDiffableDataSourceSnapshot<Int, ExactRowID>
      if commands.reset {
        for id in commands.resetForgottenIds { forgetRow(id) }
        clearMarkdownCaches(keepingCapacity: true)
        collapsedOverrides.removeAll(keepingCapacity: true)
        renderCache.removeAll()
        staleOffscreenRows.removeAll(keepingCapacity: true)
        feedLayout.invalidateAllHeights()

        let previousIds = baseSnapshot.itemIdentifiers
        let newIds = model.rows.map { ExactRowID($0.id) }
        let changedKindSet = Set(commands.resetKindChangedIds.map(ExactRowID.init))
        let keptSet = Set(previousIds).intersection(newIds)

        var nextBase = NSDiffableDataSourceSnapshot<Int, ExactRowID>()
        nextBase.appendSections([0])
        nextBase.appendItems(newIds)
        baseSnapshot = nextBase
        appliedSnapshot = nextBase

        let reconfigured = Array(keptSet.subtracting(changedKindSet))
        let reloaded = Array(keptSet.intersection(changedKindSet))
        if !reconfigured.isEmpty { appliedSnapshot.reconfigureItems(reconfigured) }
        if !reloaded.isEmpty { appliedSnapshot.reloadItems(reloaded) }
      } else if commands.structural {
        diff.removed.forEach(forgetRow)
        diff.reloaded.forEach(forgetRow)
        if isStrictSmallTailAppend(diff: diff, commands: commands, oldCount: oldCount) {
          let insertedIds = commands.insertedPositionsAsc.map { ExactRowID($0.id) }
          baseSnapshot.appendItems(insertedIds, toSection: 0)
          feedLayout.noteTailAppended(count: insertedIds.count)
          appliedSnapshot = baseSnapshot
        } else {
          if !(diff.removed.isEmpty && diff.inserted.isEmpty && diff.reloaded.isEmpty) {
            var nextBase = NSDiffableDataSourceSnapshot<Int, ExactRowID>()
            nextBase.appendSections([0])
            nextBase.appendItems(model.rows.map { ExactRowID($0.id) })
            baseSnapshot = nextBase
            feedLayout.markStructuralRebuild()
          }
          appliedSnapshot = baseSnapshot
          if !diff.reloaded.isEmpty { appliedSnapshot.reloadItems(diff.reloaded.map(ExactRowID.init)) }
        }
        if !diff.updated.isEmpty {
          let updatedKeys = diff.updated.map(ExactRowID.init)
          for key in updatedKeys {
            removeMarkdownCache(for: key)
            collapsedOverrides[key] = nil
            renderCache.remove(key)
            staleOffscreenRows.remove(key)
            feedLayout.invalidateHeight(for: key)
          }
          appliedSnapshot.reconfigureItems(updatedKeys)
        }
      } else {
        appliedSnapshot = baseSnapshot
        let updatedKeys = diff.updated.map(ExactRowID.init)
        for key in updatedKeys {
          removeMarkdownCache(for: key)
          collapsedOverrides[key] = nil
          renderCache.remove(key)
          staleOffscreenRows.remove(key)
          feedLayout.invalidateHeight(for: key)
        }
        appliedSnapshot.reconfigureItems(updatedKeys)
      }

      if oldCount == 0 && anchor.pinned && held == nil && !model.rows.isEmpty {
        feedLayout.snapToBottomOnNextPrepare = true
      }
      if let held, let position = model.position(of: held.id) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        programmaticScroll = true
        dataSource.apply(appliedSnapshot, animatingDifferences: false)
        restore(position: position, top: held.top)
        programmaticScroll = false
        CATransaction.commit()
      } else {
        dataSource.apply(appliedSnapshot, animatingDifferences: false)
      }
    }

    var textInvalidatedLayout = false
    if !commands.textUpdates.isEmpty {
      textInvalidatedLayout = updateTextInPlace(commands.textUpdates)
    }

    let layoutChanged = applySnapshot || textInvalidatedLayout
    var didFollowTail = false
    if commands.changesContentSize && anchor.pinned {
      if layoutChanged || !isWithinBottomTolerance() {
        followTailIfPinned()
        didFollowTail = true
      }
    }
    if diff.reset || !diff.inserted.isEmpty || !diff.removed.isEmpty {
      lastVisibleRange = nil
    }
    if layoutChanged || didFollowTail || !commands.changesContentSize {
      emitVisibleRange()
    }
  }

  private func advanceMarkdownCaches(from deltas: [FeedTextLaneDelta]) {
    for laneDelta in deltas {
      switch laneDelta {
      case let .append(id, lane, _, text, _):
        guard lane == .text else { continue }
        let key = ExactRowID(id)
        renderCache.remove(key)
        if var cache = markdownCaches[key], cache.isInitialized {
          cache.append(text)
          storeMarkdownCache(cache, for: key)
        }
      case let .replace(id, lane, _, _, value):
        guard lane == .text else { continue }
        let key = ExactRowID(id)
        renderCache.remove(key)
        if var cache = markdownCaches[key] {
          cache.replace(value)
          storeMarkdownCache(cache, for: key)
        }
      }
    }
  }

  private func isWithinBottomTolerance() -> Bool {
    guard collectionView.bounds.height > 0 else { return true }
    let targetY = CGFloat(max(0, Double(collectionView.contentSize.height) - viewportHeight)) - insetTop
    return abs(collectionView.contentOffset.y - targetY) <= 0.5
  }

  /// Streaming: refreshes visible cells in place, skipping `collectionViewLayout` invalidation
  /// when height is unchanged or the row is off-screen. Returns `true` iff collection view layout was invalidated.
  private func updateTextInPlace(_ updates: [FeedTextLaneUpdate]) -> Bool {

    let itemWidth = feedLayout.currentItemWidth
    var invalidationStart: Int?
    var totalDeltaH: CGFloat = 0
    var fallbackInvalidated: [IndexPath] = []

    for update in updates {
      let key = ExactRowID(update.id)
      let indexPath: IndexPath
      let row: FeedRow
      if update.position >= 0, update.position < model.rows.count,
         ExactRowID(model.rows[update.position].id) == key {
        row = model.rows[update.position]
        indexPath = IndexPath(item: update.position, section: 0)
      } else if let foundRow = model.row(exactId: key), let foundPath = dataSource.indexPath(for: key) {
        row = foundRow
        indexPath = foundPath
      } else {
        continue
      }

      renderCache.remove(key)
      guard let cell = collectionView.cellForItem(at: indexPath) as? FeedCell else {
        // Row is off-screen: clear cached height & mark stale; do not invalidate active layout/scroll per token.
        feedLayout.invalidateHeight(for: key)
        staleOffscreenRows.insert(key)
        continue
      }

      if let manual = cell as? FeedManualCell {
        let oldHeight = feedLayout.height(at: indexPath.item) ?? manual.frame.height
        manual.updateText(row, lane: update.lane)
        let contentW = max(0, itemWidth - 2 * FeedManualCell.gutter)
        let newHeight = max(1, ceil(manual.contentHeight(width: contentW) + 2 * FeedManualCell.vertical))
        if let deltaH = feedLayout.updateMeasuredHeight(at: indexPath.item, exactId: key, to: newHeight) {
          totalDeltaH += deltaH
          invalidationStart = min(invalidationStart ?? indexPath.item, indexPath.item)
        } else if abs(newHeight - oldHeight) <= 0.5 {
          // Height unchanged: update cell's own subviews (e.g. FeedUserCell bubble widening) without re-laying out collectionView.
          manual.layoutIfNeeded()
        }
      } else if let tool = cell as? FeedToolCell {
        let wasHidden = tool.isOutputHidden
        tool.updateText(row, lane: update.lane)
        if wasHidden && tool.isOutputHidden {
          // Collapsed tool streaming output: height cannot change.
          continue
        }
        feedLayout.invalidateHeight(for: key)
        fallbackInvalidated.append(indexPath)
      } else {
        cell.updateText(row, lane: update.lane)
        feedLayout.invalidateHeight(for: key)
        fallbackInvalidated.append(indexPath)
      }
    }

    if invalidationStart == nil && fallbackInvalidated.isEmpty {
      return false
    }

    let context = UICollectionViewLayoutInvalidationContext()
    var paths: [IndexPath] = []
    if let start = invalidationStart {
      paths.append(contentsOf: feedLayout.affectedIndexPaths(from: start))
    }
    if !fallbackInvalidated.isEmpty {
      for path in fallbackInvalidated where !paths.contains(path) {
        paths.append(path)
      }
    }
    if !paths.isEmpty {
      context.invalidateItems(at: paths)
    }
    if abs(totalDeltaH) > 0.5 {
      context.contentSizeAdjustment = CGSize(width: 0, height: totalDeltaH)
    }
    feedLayout.invalidateLayout(with: context)
    return true
  }

  private func forgetRow(_ id: String) {
    let key = ExactRowID(id)
    removeMarkdownCache(for: key)
    collapsedOverrides[key] = nil
    renderCache.remove(key)
    staleOffscreenRows.remove(key)
    feedLayout.invalidateHeight(for: key)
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

  public func scrollToBottom(animated: Bool) {
    flushStaleOffscreenRows()
    collectionView.layoutIfNeeded()
    // Re-arms the pin even after the user scrolled away, so the next streamed rows are followed.
    let result = anchor.repin(contentHeight: Double(collectionView.contentSize.height), viewport: viewportHeight)
    if let target = result.target { scrollTo(anchorOffset: target, animated: animated) }
    if !animated {
      // Second pass settles newly mounted tail cells after jumping from afar.
      collectionView.layoutIfNeeded()
      if let settled = anchor.contentChanged(contentHeight: Double(collectionView.contentSize.height), viewport: viewportHeight) {
        scrollTo(anchorOffset: settled, animated: false)
      }
    }
    if let event = result.emit { emitScroll(event) }
  }

  /// Re-measures stale off-screen rows whose text grew while unmounted before jumping to the tail.
  private func flushStaleOffscreenRows() {
    guard !staleOffscreenRows.isEmpty else { return }
    let stale = staleOffscreenRows
    staleOffscreenRows.removeAll(keepingCapacity: true)
    var minItem: Int?
    for key in stale {
      feedLayout.invalidateHeight(for: key)
      if let pos = model.position(of: key) {
        minItem = min(minItem ?? pos, pos)
      }
    }
    if let minItem {
      let context = UICollectionViewLayoutInvalidationContext()
      context.invalidateItems(at: feedLayout.affectedIndexPaths(from: minItem))
      feedLayout.invalidateLayout(with: context)
    }
  }

  public func setHistoryMode(_ mode: String) {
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

  public func prepareForHistory() -> [String: Any] {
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
    onHistoryEdge?(["rowId": held.id, "top": held.top, "atStart": atStart, "action": action])
  }

  public func scrollViewWillBeginDragging(_ scrollView: UIScrollView) { draggingHistory = true }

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

  public func scrollViewDidScroll(_ scrollView: UIScrollView) {
    collectionView.retryFormulaPaints()
    if scrollView.contentOffset.y + insetTop > 160 { earlierArmed = true }
    // Self-sizing and our own offset changes move contentOffset too; only a finger may unpin.
    let user = !programmaticScroll && (scrollView.isDragging || scrollView.isDecelerating)
    let event = anchor.scrolled(offset: Double(scrollView.contentOffset.y + insetTop),
                                contentHeight: Double(scrollView.contentSize.height), viewport: viewportHeight, user: user)
    if let event { emitScroll(event) }
  }

  public func scrollViewDidEndDecelerating(_ scrollView: UIScrollView) { finishHistoryDrag(); emitVisibleRange() }

  public func scrollViewDidEndDragging(_ scrollView: UIScrollView, willDecelerate decelerate: Bool) {
    if !decelerate { finishHistoryDrag(); emitVisibleRange() }
  }

  public func scrollViewDidEndScrollingAnimation(_ scrollView: UIScrollView) { emitVisibleRange() }

  /// Jump to a row (a linked message, an unread divider): the pin releases so streaming leaves the reader there.
  /// False for an unknown row.
  @discardableResult
  public func scrollToRow(_ rowId: String, position: String, animated: Bool) -> Bool {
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
    guard collectionView.bounds.height > 0, collectionView.bounds.width > 0 else { return }
    let y = collectionView.contentOffset.y
    let top = y + insetTop
    let bottom = y + collectionView.bounds.height - insetBottom
    let sortedPaths = collectionView.indexPathsForVisibleItems.sorted()

    var firstAnchor: (id: ExactRowID, top: CGFloat)?
    var firstVisible: ExactRowID?
    var lastVisible: ExactRowID?

    for path in sortedPaths {
      guard let frame = collectionView.layoutAttributesForItem(at: path)?.frame,
            let id = dataSource.itemIdentifier(for: path) else { continue }
      if firstAnchor == nil && frame.maxY > top {
        firstAnchor = (id, frame.minY - y)
      }
      if min(frame.maxY, bottom) - max(frame.minY, top) > 1 {
        if firstVisible == nil { firstVisible = id }
        lastVisible = id
      }
    }

    if historyMode != "none", let held = firstAnchor {
      let distance = top
      if distance > 160 { earlierArmed = true }
      let atStart = distance <= 1
      if let last = reportedHistory, last == (held.id, held.top, atStart) {
        // unchanged
      } else {
        reportedHistory = (held.id, held.top, atStart)
        onHistoryEdge?(["rowId": held.id.raw, "top": held.top, "atStart": atStart, "action": "position"])
      }
    }

    let range = (firstVisible, lastVisible)
    if let last = lastVisibleRange, last.0 == range.0, last.1 == range.1 { return }
    lastVisibleRange = range
    onVisibleRangeChange?([
      "firstRowId": firstVisible?.raw ?? NSNull(),
      "lastRowId": lastVisible?.raw ?? NSNull(),
      "revision": model.revision,
    ])
  }

  @objc private func backgroundTapped(_ recognizer: UITapGestureRecognizer) {
    handleBackgroundTap(at: recognizer.location(in: collectionView))
  }

  /// A tap that lands on no row (empty space above, between or below rows), e.g. to dismiss the keyboard.
  public func handleBackgroundTap(at point: CGPoint) {
    if collectionView.indexPathForItem(at: point) == nil { onBackgroundTap?([:]) }
  }

  private func emitScroll(_ event: ScrollPositionEvent) {
    onScrollPositionChange?(["pinned": event.pinned, "nearBottom": event.nearBottom])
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
        guard let self else { return }
        self.webViews.setPressure(pressure)
        if pressure != .normal {
          self.renderCache.removeAll()
          self.clearMarkdownCaches(keepingCapacity: false)
          self.feedLayout.purgeCachedHeights()
        }
      })
    }
  }

  private func webViewEvicted(_ rowId: String) {
    guard let indexPath = dataSource.indexPath(for: ExactRowID(rowId)),
          let cell = collectionView.cellForItem(at: indexPath) as? FeedWebViewCell else { return }
    cell.showRestore()
  }

  public func evaluateInWebView(rowId: String, script: String, completion: @escaping (Bool) -> Void) {
    webViews.evaluate(rowId, script: script, completion: completion)
  }

  // MARK: FeedCellHost

  func emit(_ event: String, _ payload: [String: Any]) {
    switch event {
    case "onApprovalDecision": onApprovalDecision?(payload)
    case "onSteer": onSteer?(payload)
    case "onOpenThread": onOpenThread?(payload)
    case "onOpenArtifact": onOpenArtifact?(payload)
    case "onUseArtifactTemplate": onUseArtifactTemplate?(payload)
    case "onOpenFileLink": onOpenFileLink?(payload)
    case "onOpenLink": onOpenLink?(payload)
    case "onOpenMedia": onOpenMedia?(payload)
    case "onOpenTurnDiff": onOpenTurnDiff?(payload)
    case "onCopyCode": onCopyCode?(payload)
    case "onToggleRow": onToggleRow?(payload)
    case "onWebViewMessage": onWebViewMessage?(payload)
    case "onRowAction": onRowAction?(payload)
    default: break
    }
  }

  func isCollapsed(_ row: FeedRow) -> Bool {
    collapsedOverrides[ExactRowID(row.id)] ?? (row.fields["collapsed"]?.bool ?? (row.kind == .tool || row.kind == .reasoning))
  }

  func toggle(row: FeedRow, collapsed: Bool) {
    let key = ExactRowID(row.id)
    collapsedOverrides[key] = collapsed
    renderCache.remove(key)
    staleOffscreenRows.remove(key)
    feedLayout.invalidateHeight(for: key)
    var snapshot = baseSnapshot
    if snapshot.indexOfItem(key) != nil {
      snapshot.reconfigureItems([key])
      dataSource.apply(snapshot, animatingDifferences: false)
    }
    emit("onToggleRow", ["rowId": row.id, "collapsed": collapsed])
  }

  func markdown(rowId: String, text: String) -> (blocks: [MarkdownBlock], unchangedPrefix: Int) {
    let parsed = markdownSplit(rowId: rowId, text: text)
    return (parsed.stable + parsed.tail, parsed.unchangedPrefix)
  }

  func markdownSplit(rowId: String, text: String) -> (stable: [MarkdownBlock], tail: [MarkdownBlock], unchangedPrefix: Int, textVersion: UInt64) {
    let key = ExactRowID(rowId)
    if let existing = markdownCaches[key], existing.isInitialized {
      storeMarkdownCache(existing, for: key)
      return (existing.stableBlocks, existing.tailBlocks, existing.unchangedPrefix, existing.version)
    }
    var cache = markdownCaches[key] ?? MarkdownCache()
    cache.replace(text)
    storeMarkdownCache(cache, for: key)
    return (cache.stableBlocks, cache.tailBlocks, cache.unchangedPrefix, cache.version)
  }
}

/// Reports content size changes (self-sizing cells settle after layout, not only on batches).
final class FeedCollectionView: UICollectionView {
  var deferredFormulas: [ObjectIdentifier: FeedFormulaTarget] = [:]

  public override func layoutSubviews() {
    super.layoutSubviews()
    retryFormulaPaints()
  }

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
#endif
