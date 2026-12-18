#if canImport(UIKit)
import UIKit

/// Pluggable LaTeX math rasterizer decoupling `GoatThreadFeedCore` from any specific math engine
/// (such as `ReactNativeEnrichedMarkdown` / `RaTeXEngine`).
public protocol MathRasterizer: AnyObject, Sendable {
  /// Draws the parsed TeX formula inside `context` fitted to the attachment box metrics.
  /// Returns `true` when rendered, or `false` to fall back to readable plain-text rendering.
  func draw(
    tex: String,
    displayMode: Bool,
    fontSize: CGFloat,
    color: UIColor,
    in context: CGContext,
    boxWidth: CGFloat,
    boxHeight: CGFloat,
    baseline: CGFloat
  ) -> Bool
}

/// Process-wide registry for the active `MathRasterizer`.
/// React Native (`GoatThreadFeedNative`) injects its `RaTeXEngine`/`RaTeXRenderer` implementation
/// at module startup; standalone native apps may inject any `MathRasterizer` or omit one.
public final class FeedMathRasterizerRegistry: @unchecked Sendable {
  public static let shared = FeedMathRasterizerRegistry()
  private let lock = NSLock()
  private var current: (any MathRasterizer)?

  private init() {}

  public var rasterizer: (any MathRasterizer)? {
    get { lock.withLock { current } }
    set { lock.withLock { current = newValue } }
  }

  public func register(_ rasterizer: (any MathRasterizer)?) {
    lock.withLock { current = rasterizer }
  }
}

extension MarkdownRun {
  var displayFormula: Bool { kind == .math && (text.hasPrefix("$$") || text.hasPrefix("\\[")) }
}

private struct FormulaKey: Hashable {
  let source: String
  let tex: String
  let display: Bool
  let size: CGFloat
  let ink: UIColor
  let scale: CGFloat
  let width: CGFloat
  let height: CGFloat
  let baseline: CGFloat
}

/// The attachment's bounds never depend on completion or eviction. Cached styled strings
/// only retain this descriptor. The image is borrowed during drawText and then released.
final class FeedMathAttachment: NSTextAttachment {
  let source: String
  fileprivate let key: FormulaKey
  private static let command = try! NSRegularExpression(pattern: #"\\(?:text|mathbf|mathrm|mathit|frac)|[{}^_]|\\[a-zA-Z]+"#)

  init(_ run: MarkdownRun, font: UIFont, ink: UIColor, standalone: Bool = false) {
    source = run.text
    let trim = run.displayFormula || source.hasPrefix("\\") ? 2 : 1
    let tex = String(source.dropFirst(trim).dropLast(trim)).trimmingCharacters(in: .whitespacesAndNewlines)
    let size = font.pointSize
    let scale = max(1, UITraitCollection.current.displayScale)
    let width: CGFloat
    if standalone {
      width = min(4096 / scale, ceil((source.replacingOccurrences(of: "\n", with: " ") as NSString)
        .size(withAttributes: [.font: font]).width))
    } else {
      let visible = NSMutableString(string: tex)
      for match in Self.command.matches(in: tex, range: NSRange(location: 0, length: visible.length)).reversed() {
        let value = visible.substring(with: match.range)
        let formatting = ["\\text", "\\mathbf", "\\mathrm", "\\mathit", "\\frac"].contains(value)
        visible.replaceCharacters(in: match.range, with: value.count == 1 || formatting ? "" : "M")
      }
      width = min(size * 14, ceil(visible.size(withAttributes: [.font: font]).width + size * 0.4))
    }
    let ascent = ceil(size * (standalone ? 1.9 : 0.96))
    let descent = ceil(size * (standalone ? 1.4 : 0.34))
    key = FormulaKey(source: source, tex: tex, display: run.displayFormula, size: size, ink: ink, scale: scale,
                     width: max(1, width), height: ascent + descent, baseline: ascent)
    super.init(data: nil, ofType: nil)
    bounds = CGRect(x: 0, y: -descent, width: key.width, height: key.height)
  }

  required init?(coder: NSCoder) { return nil }
}

/// A tall cell can stay attached as a formula leaves and re-enters the viewport.
/// Remember only unresolved bindings. No timers, cell retention or whole-list visits.
struct FeedFormulaTarget {
  weak var view: FeedTextView?
  let row: ExactRowID?
  let version: UInt64

  init(_ view: FeedTextView) {
    self.view = view
    row = view.formulaRow
    version = view.formulaVersion
  }

  var bound: FeedTextView? {
    guard let view, view.formulaRow == row, view.formulaVersion == version else { return nil }
    return view
  }

  func visible(in collection: FeedCollectionView) -> FeedTextView? {
    guard let view = bound else { return nil }
    guard view.convert(view.bounds, to: collection).intersects(collection.bounds) else {
      collection.deferredFormulas[ObjectIdentifier(view)] = self
      return nil
    }
    return view
  }

  var current: FeedTextView? {
    guard let view = bound, view.window != nil, !view.isHidden else { return nil }
    var parent = view.superview
    while let ancestor = parent {
      if let collection = ancestor as? FeedCollectionView { return visible(in: collection) }
      parent = ancestor.superview
    }
    return view
  }
}

extension FeedCollectionView {
  @discardableResult
  func retryFormulaPaints() -> Int {
    guard !deferredFormulas.isEmpty else { return 0 }
    var count = 0
    for (id, target) in deferredFormulas {
      guard let label = target.bound, label.isDescendant(of: self) else {
        deferredFormulas.removeValue(forKey: id)
        continue
      }
      if label.convert(label.bounds, to: self).intersects(bounds) {
        deferredFormulas.removeValue(forKey: id)
        label.setNeedsDisplay()
        count += 1
      }
    }
    return count
  }
}

/// Single-flight renderer. Only the main queue touches pending work and the pixel cache.
private final class FeedFormulaRenderer {
  static let shared = FeedFormulaRenderer()
  private let worker = DispatchQueue(label: "goat.feed.math", qos: .userInitiated)
  private var images: [FormulaKey: UIImage] = [:]
  private var order: [FormulaKey] = []
  private var bytes = 0
  private var pending: [FormulaKey: [FeedFormulaTarget]] = [:]
  private var queue: [FormulaKey] = []

  func image(_ key: FormulaKey, for view: FeedTextView) -> UIImage? {
    if let hit = images[key] { return hit }
    let target = FeedFormulaTarget(view)
    guard target.current != nil else { return nil }
    if var targets = pending[key] {
      if targets.contains(where: { $0.current === view }) { return nil }
      targets.removeAll { $0.current == nil }
      if targets.count < 64 {
        targets.append(target)
        pending[key] = targets
      } else {
        view.setNeedsDisplay()
      }
    } else if queue.count < 64 {
      pending[key] = [target]
      queue.append(key)
      if queue.count == 1 { next() }
    } else {
      view.setNeedsDisplay()
    }
    return nil
  }

  private func next() {
    while let key = queue.first {
      guard pending[key]?.contains(where: { $0.current != nil }) == true else {
        pending.removeValue(forKey: key)
        queue.removeFirst()
        continue
      }
      worker.async {
        let image = Self.rasterize(key)
        DispatchQueue.main.async { self.complete(key, image) }
      }
      return
    }
  }

  private func complete(_ key: FormulaKey, _ image: UIImage) {
    func cost(_ image: UIImage) -> Int {
      guard let cg = image.cgImage else { return 512 }
      return cg.bytesPerRow * cg.height + 512
    }
    bytes += cost(image)
    while !order.isEmpty && (order.count >= 128 || bytes > 8 * 1024 * 1024) {
      if let old = images.removeValue(forKey: order.removeFirst()) { bytes -= cost(old) }
    }
    images[key] = image
    order.append(key)
    queue.removeFirst()
    pending.removeValue(forKey: key)?.forEach { $0.current?.setNeedsDisplay() }
    next()
  }

  private static func rasterize(_ key: FormulaKey) -> UIImage {
    let size = CGSize(width: key.width, height: key.height)
    let format = UIGraphicsImageRendererFormat()
    format.scale = min(key.scale, 4096 / key.width, 512 / key.height)
    format.preferredRange = .standard
    return UIGraphicsImageRenderer(size: size, format: format).image { renderer in
      let context = renderer.cgContext
      if let rasterizer = FeedMathRasterizerRegistry.shared.rasterizer,
         rasterizer.draw(
           tex: key.tex,
           displayMode: key.display,
           fontSize: key.size,
           color: key.ink,
           in: context,
           boxWidth: key.width,
           boxHeight: key.height,
           baseline: key.baseline
         ) {
        return
      }
      // Cache an invalid formula as readable source without reporting the user's text to logs.
      let font = UIFont.systemFont(ofSize: key.size)
      let raw = key.source.replacingOccurrences(of: "\n", with: " ") as NSString
      let attributes: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: key.ink]
      let scale = min(1, key.width / max(1, raw.size(withAttributes: attributes).width))
      context.translateBy(x: 0, y: key.baseline - font.ascender * scale)
      context.scaleBy(x: scale, y: scale)
      raw.draw(at: .zero, withAttributes: attributes)
    }
  }
}

extension FeedTextView {
  func bindFormulaText(_ value: NSAttributedString, attachments: [FeedMathAttachment], row: ExactRowID?) {
    if !attachments.isEmpty || !formulas.isEmpty {
      formulaRow = row
      formulaVersion &+= 1
      formulas = attachments
      if attachments.isEmpty {
        accessibilityLabel = nil
      } else {
        let spoken = NSMutableString(string: value.string)
        value.enumerateAttribute(.attachment, in: NSRange(location: 0, length: value.length), options: .reverse) { item, range, _ in
          if let formula = item as? FeedMathAttachment { spoken.replaceCharacters(in: range, with: formula.source) }
        }
        accessibilityLabel = spoken as String
      }
    }
    attributedText = value
  }

  func drawFormulaText(in rect: CGRect) {
    for formula in formulas { formula.image = FeedFormulaRenderer.shared.image(formula.key, for: self) }
    defer { for formula in formulas { formula.image = nil } }
    attributedText?.draw(with: rect, options: [.usesLineFragmentOrigin, .usesFontLeading], context: nil)
  }
}

/// Reuse a single scrolling label for standalone displays wider than the column.
final class FeedFormulaView: UIScrollView {
  private let label = FeedTextView()

  func bind(_ formula: FeedMathAttachment, row: ExactRowID?) {
    if label.superview == nil { addSubview(label) }
    label.bindFormulaText(NSAttributedString(attachment: formula), attachments: [formula], row: row)
    let size = CGSize(width: formula.bounds.width, height: formula.bounds.height)
    label.frame = CGRect(origin: .zero, size: size)
    contentSize = size
    contentOffset = .zero
  }

  override func sizeThatFits(_ size: CGSize) -> CGSize { contentSize }
}
#endif
