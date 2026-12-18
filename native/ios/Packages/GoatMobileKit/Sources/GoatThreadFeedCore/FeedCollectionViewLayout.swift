#if canImport(UIKit)
import UIKit

/// Single-column vertical chat layout backed by a Fenwick tree (Binary Indexed Tree) of item heights.
/// Replaces `UICollectionViewCompositionalLayout`'s O(N) per-invalidation section solver with:
/// - O(log N) item origin lookup (`prefixSum`) and viewport binary search (`layoutAttributesForElements`)
/// - O(log N) / O(1)-tail height updates without rebuilding unaffected items
/// - Keyed height cache across structural updates & scroll reuse, invalidated on itemWidth / theme / Dynamic Type
final class FeedCollectionViewLayout: UICollectionViewLayout {
  static let estimatedHeight: CGFloat = 64
  static let maxCachedHeights = 512

  private let sideInsets: FeedSideInsets
  /// Supplies the data source's `ExactRowID` for a given live index path item (never reads `model.rows` directly
  /// out of sync with `collectionView.numberOfItems(inSection: 0)`).
  var itemIdProvider: ((Int) -> ExactRowID?)?
  /// Optional hook invoked during `prepare()` on an initial pinned open so UIKit mounts the tail directly
  /// instead of first mounting and discarding top rows at `contentOffset.y = 0`.
  var onInitialPinnedSnap: ((CGFloat) -> Void)?
  var snapToBottomOnNextPrepare = false

  private var itemCount = 0
  private var heights: [CGFloat] = []
  /// 1-indexed Fenwick tree over `heights`.
  private var bit: [CGFloat] = []
  private var totalHeight: CGFloat = 0

  private var preparedBoundsWidth: CGFloat = -1
  private var preparedItemWidth: CGFloat = -1
  private var needsFullRebuild = true
  private var pendingTailAppendCount = 0

  /// Measured heights keyed by `ExactRowID` at `preparedItemWidth`, bounded to avoid unbounded growth.
  private var cachedHeights: [ExactRowID: CGFloat] = [:]
  private var cachedHeightGeneration: [ExactRowID: UInt64] = [:]
  private var cachedHeightOrder: [(id: ExactRowID, gen: UInt64)] = []
  private var cachedHeightOrderHead = 0
  private var nextCachedHeightGen: UInt64 = 0

  init(sideInsets: FeedSideInsets) {
    self.sideInsets = sideInsets
    super.init()
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) { fatalError("init(coder:) is unused") }

  var currentItemWidth: CGFloat {
    guard let cv = collectionView else { return 0 }
    return max(0, cv.bounds.width - sideInsets.extraLeft - sideInsets.extraRight)
  }

  func markStructuralRebuild() {
    needsFullRebuild = true
    pendingTailAppendCount = 0
  }

  func noteTailAppended(count: Int) {
    guard !needsFullRebuild, count > 0 else {
      needsFullRebuild = true
      pendingTailAppendCount = 0
      return
    }
    pendingTailAppendCount += count
  }

  func invalidateHeight(for id: ExactRowID) {
    cachedHeights.removeValue(forKey: id)
    cachedHeightGeneration.removeValue(forKey: id)
  }

  func invalidateAllHeights() {
    cachedHeights.removeAll(keepingCapacity: true)
    cachedHeightGeneration.removeAll(keepingCapacity: true)
    cachedHeightOrder.removeAll(keepingCapacity: true)
    cachedHeightOrderHead = 0
    needsFullRebuild = true
    pendingTailAppendCount = 0
  }

  /// Releases the height lookup dictionary on memory warning without disrupting active Fenwick heights.
  func purgeCachedHeights() {
    cachedHeights.removeAll(keepingCapacity: false)
    cachedHeightGeneration.removeAll(keepingCapacity: false)
    cachedHeightOrder.removeAll(keepingCapacity: false)
    cachedHeightOrderHead = 0
  }

  var cachedHeightCount: Int { cachedHeights.count }
  var cachedHeightOrderCountForTesting: Int { cachedHeightOrder.count - cachedHeightOrderHead }

  func cachedHeight(for id: ExactRowID) -> CGFloat? {
    cachedHeights[id]
  }

  private func recordCachedHeight(_ height: CGFloat, for id: ExactRowID) {
    nextCachedHeightGen &+= 1
    let gen = nextCachedHeightGen
    cachedHeights[id] = height
    cachedHeightGeneration[id] = gen
    cachedHeightOrder.append((id: id, gen: gen))
    while cachedHeights.count > Self.maxCachedHeights, cachedHeightOrderHead < cachedHeightOrder.count {
      let entry = cachedHeightOrder[cachedHeightOrderHead]
      cachedHeightOrderHead += 1
      if cachedHeightGeneration[entry.id] == entry.gen {
        cachedHeights.removeValue(forKey: entry.id)
        cachedHeightGeneration.removeValue(forKey: entry.id)
      }
    }
    if cachedHeightOrderHead >= Self.maxCachedHeights ||
       cachedHeightOrder.count > Self.maxCachedHeights * 2 {
      var compacted: [(id: ExactRowID, gen: UInt64)] = []
      compacted.reserveCapacity(cachedHeights.count)
      for i in cachedHeightOrderHead..<cachedHeightOrder.count {
        let entry = cachedHeightOrder[i]
        if cachedHeightGeneration[entry.id] == entry.gen {
          compacted.append(entry)
        }
      }
      cachedHeightOrder = compacted
      cachedHeightOrderHead = 0
    }
  }

  func height(at index: Int) -> CGFloat? {
    guard index >= 0, index < itemCount else { return nil }
    return heights[index]
  }

  /// Updates an item's measured height directly in O(log N) and records it in the keyed cache.
  /// Returns the height delta (`newHeight - oldHeight`), or `nil` if unchanged or out of range.
  @discardableResult
  func updateMeasuredHeight(at index: Int, exactId: ExactRowID?, to rawHeight: CGFloat) -> CGFloat? {
    let clamped = max(1, ceil(rawHeight))
    if let exactId {
      recordCachedHeight(clamped, for: exactId)
    }
    guard index >= 0, index < itemCount else { return nil }
    let old = heights[index]
    let delta = clamped - old
    if abs(delta) <= 0.5 { return nil }
    heights[index] = clamped
    totalHeight += delta
    bitAdd(index, delta)
    return delta
  }

  // MARK: - UICollectionViewLayout

  override func prepare() {
    super.prepare()
    guard let cv = collectionView, cv.numberOfSections > 0 else {
      itemCount = 0
      heights.removeAll(keepingCapacity: true)
      bit.removeAll(keepingCapacity: true)
      totalHeight = 0
      needsFullRebuild = false
      pendingTailAppendCount = 0
      snapToBottomOnNextPrepare = false
      return
    }

    let boundsW = cv.bounds.width
    let itemW = max(0, boundsW - sideInsets.extraLeft - sideInsets.extraRight)
    if abs(itemW - preparedItemWidth) > 0.5 {
      cachedHeights.removeAll(keepingCapacity: true)
      cachedHeightGeneration.removeAll(keepingCapacity: true)
      cachedHeightOrder.removeAll(keepingCapacity: true)
      cachedHeightOrderHead = 0
      needsFullRebuild = true
      pendingTailAppendCount = 0
    }
    preparedBoundsWidth = boundsW
    preparedItemWidth = itemW

    let count = cv.numberOfItems(inSection: 0)
    if !needsFullRebuild {
      if count == itemCount {
        pendingTailAppendCount = 0
        performInitialPinnedSnapIfNeeded(in: cv, count: count)
        return
      }
      if pendingTailAppendCount > 0 && count == itemCount + pendingTailAppendCount {
        appendTailItems(newCount: count)
        pendingTailAppendCount = 0
        performInitialPinnedSnapIfNeeded(in: cv, count: count)
        return
      }
    }

    rebuildAll(count: count)
    needsFullRebuild = false
    pendingTailAppendCount = 0
    performInitialPinnedSnapIfNeeded(in: cv, count: count)
  }

  private func performInitialPinnedSnapIfNeeded(in cv: UICollectionView, count: Int) {
    guard snapToBottomOnNextPrepare else { return }
    snapToBottomOnNextPrepare = false
    guard cv.bounds.height > 0, count > 0 else { return }
    let viewport = cv.bounds.height - cv.contentInset.top - cv.contentInset.bottom
    let targetY = max(0, totalHeight - viewport) - cv.contentInset.top
    if abs(cv.contentOffset.y - targetY) > 0.5 {
      onInitialPinnedSnap?(targetY)
    }
  }

  override var collectionViewContentSize: CGSize {
    CGSize(width: max(0, preparedBoundsWidth), height: totalHeight)
  }

  override func layoutAttributesForElements(in rect: CGRect) -> [UICollectionViewLayoutAttributes]? {
    guard itemCount > 0, rect.height > 0, rect.maxY > 0, rect.minY < totalHeight else { return [] }
    let start = firstIndex(whereMaxYExceeds: rect.minY)
    guard start < itemCount else { return [] }
    var y = prefixSum(before: start)
    let x = sideInsets.extraLeft
    let width = preparedItemWidth
    var result: [UICollectionViewLayoutAttributes] = []
    result.reserveCapacity(24)
    var index = start
    while index < itemCount && y < rect.maxY {
      let h = heights[index]
      let attrs = UICollectionViewLayoutAttributes(forCellWith: IndexPath(item: index, section: 0))
      attrs.frame = CGRect(x: x, y: y, width: width, height: h)
      result.append(attrs)
      y += h
      index += 1
    }
    return result
  }

  override func layoutAttributesForItem(at indexPath: IndexPath) -> UICollectionViewLayoutAttributes? {
    guard indexPath.section == 0, indexPath.item >= 0, indexPath.item < itemCount else { return nil }
    let attrs = UICollectionViewLayoutAttributes(forCellWith: indexPath)
    attrs.frame = CGRect(
      x: sideInsets.extraLeft,
      y: prefixSum(before: indexPath.item),
      width: preparedItemWidth,
      height: heights[indexPath.item]
    )
    return attrs
  }

  override func shouldInvalidateLayout(forBoundsChange newBounds: CGRect) -> Bool {
    abs(newBounds.width - preparedBoundsWidth) > 0.5
  }

  override func shouldInvalidateLayout(
    forPreferredLayoutAttributes preferredAttributes: UICollectionViewLayoutAttributes,
    withOriginalAttributes originalAttributes: UICollectionViewLayoutAttributes
  ) -> Bool {
    guard preferredAttributes.representedElementCategory == .cell,
          preferredAttributes.indexPath.section == 0,
          preferredAttributes.indexPath.item >= 0,
          preferredAttributes.indexPath.item < itemCount else { return false }
    let targetHeight = max(1, ceil(preferredAttributes.size.height))
    return abs(targetHeight - originalAttributes.size.height) > 0.5
  }

  override func invalidationContext(
    forPreferredLayoutAttributes preferredAttributes: UICollectionViewLayoutAttributes,
    withOriginalAttributes originalAttributes: UICollectionViewLayoutAttributes
  ) -> UICollectionViewLayoutInvalidationContext {
    let context = super.invalidationContext(
      forPreferredLayoutAttributes: preferredAttributes,
      withOriginalAttributes: originalAttributes
    )
    let item = preferredAttributes.indexPath.item
    guard preferredAttributes.indexPath.section == 0, item >= 0, item < itemCount else { return context }
    let newHeight = max(1, ceil(preferredAttributes.size.height))
    let exactId = itemIdProvider?(item)
    guard let delta = updateMeasuredHeight(at: item, exactId: exactId, to: newHeight) else { return context }
    context.contentSizeAdjustment = CGSize(width: 0, height: delta)
    context.invalidateItems(at: affectedIndexPaths(from: item))
    return context
  }

  /// Computes the index paths whose layout attributes must refresh when item `start` changes height:
  /// - For the streaming tail (`start == itemCount - 1`): strictly `[IndexPath(item: start, section: 0)]` in O(1).
  /// - For interior height changes (`start < itemCount - 1`): all items `start..<itemCount` so UIKit's
  ///   internal attribute cache never serves stale pre-delta `origin.y` frames for previously visited items below.
  func affectedIndexPaths(from start: Int) -> [IndexPath] {
    guard start >= 0, start < itemCount else { return [] }
    if start == itemCount - 1 {
      return [IndexPath(item: start, section: 0)]
    }
    var paths: [IndexPath] = []
    paths.reserveCapacity(itemCount - start)
    for item in start..<itemCount {
      paths.append(IndexPath(item: item, section: 0))
    }
    return paths
  }

  override func invalidateLayout(with context: UICollectionViewLayoutInvalidationContext) {
    if context.invalidateEverything || context.invalidateDataSourceCounts {
      if context.invalidateEverything {
        needsFullRebuild = true
        pendingTailAppendCount = 0
      } else if pendingTailAppendCount == 0 {
        needsFullRebuild = true
      }
    }
    super.invalidateLayout(with: context)
  }

  // MARK: - Fenwick Tree (1-indexed)

  private func rebuildAll(count: Int) {
    itemCount = count
    heights.removeAll(keepingCapacity: true)
    heights.reserveCapacity(count)
    bit = Array(repeating: 0, count: count + 1)
    var sum: CGFloat = 0
    for i in 0..<count {
      let h: CGFloat
      if let id = itemIdProvider?(i), let cached = cachedHeights[id] {
        h = cached
      } else {
        h = Self.estimatedHeight
      }
      heights.append(h)
      sum += h
      let bitIdx = i + 1
      bit[bitIdx] += h
      let parent = bitIdx + (bitIdx & -bitIdx)
      if parent <= count {
        bit[parent] += bit[bitIdx]
      }
    }
    totalHeight = sum
  }

  private func appendTailItems(newCount: Int) {
    let oldCount = itemCount
    heights.reserveCapacity(newCount)
    if bit.count < newCount + 1 {
      bit.append(contentsOf: repeatElement(0, count: (newCount + 1) - bit.count))
    }
    itemCount = newCount
    for i in oldCount..<newCount {
      let h: CGFloat
      if let id = itemIdProvider?(i), let cached = cachedHeights[id] {
        h = cached
      } else {
        h = Self.estimatedHeight
      }
      heights.append(h)
      totalHeight += h
      // Populate bit[i + 1] from existing prefix entries in O(log N) instead of rebuilding 0..<oldCount.
      let bitIdx = i + 1
      var acc = h
      var step = 1
      while (bitIdx & step) == 0 {
        acc += bit[bitIdx - step]
        step <<= 1
      }
      bit[bitIdx] = acc
    }
  }

  private func bitAdd(_ zeroBasedIndex: Int, _ delta: CGFloat) {
    var i = zeroBasedIndex + 1
    let n = itemCount
    while i <= n {
      bit[i] += delta
      i += i & -i
    }
  }

  private func prefixSum(before count: Int) -> CGFloat {
    if count <= 0 { return 0 }
    if count >= itemCount { return totalHeight }
    var sum: CGFloat = 0
    var i = count
    while i > 0 {
      sum += bit[i]
      i -= i & -i
    }
    return sum
  }

  /// Largest 0-based index `idx` whose prefix sum `sum(heights[0..<idx]) <= y` (i.e. first item whose `maxY > y`).
  private func firstIndex(whereMaxYExceeds y: CGFloat) -> Int {
    if y <= 0 { return 0 }
    var pos = 0
    var acc: CGFloat = 0
    var step = 1
    while (step << 1) <= itemCount { step <<= 1 }
    while step > 0 {
      let next = pos + step
      if next <= itemCount && acc + bit[next] <= y {
        acc += bit[next]
        pos = next
      }
      step >>= 1
    }
    return pos
  }
}
#endif
