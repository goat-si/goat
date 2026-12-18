#if !GOAT_FEED_TEST && canImport(ReactNativeEnrichedMarkdown)
import ReactNativeEnrichedMarkdown
import UIKit

/// React Native adapter injecting `ReactNativeEnrichedMarkdown`'s `RaTeXEngine`/`RaTeXRenderer`
/// into `GoatThreadFeedCore`'s `FeedMathRasterizerRegistry`.
final class FeedRaTeXMathRasterizer: MathRasterizer, @unchecked Sendable {
  static let shared = FeedRaTeXMathRasterizer()

  func draw(
    tex: String,
    displayMode: Bool,
    fontSize: CGFloat,
    color: UIColor,
    in context: CGContext,
    boxWidth: CGFloat,
    boxHeight: CGFloat,
    baseline: CGFloat
  ) -> Bool {
    guard let list = try? RaTeXEngine.shared.parse(tex, displayMode: displayMode, color: color) else {
      return false
    }
    let math = RaTeXRenderer(displayList: list, fontSize: fontSize)
    guard math.width.isFinite, math.totalHeight.isFinite, math.width > 0, math.totalHeight > 0 else {
      return false
    }
    let factor = min(
      1,
      boxWidth / math.width,
      baseline / max(1, math.height),
      (boxHeight - baseline) / max(1, math.depth)
    )
    context.translateBy(
      x: displayMode ? 0 : (boxWidth - math.width * factor) / 2,
      y: baseline - math.height * factor
    )
    context.scaleBy(x: factor, y: factor)
    math.draw(in: context)
    return true
  }
}
#endif
