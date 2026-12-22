#if canImport(UIKit)
import Testing
import UIKit
@testable import GoatThreadFeedCore

/// A tab with no stop left makes TextKit give up on the line: `UILabel` measured a 40-item list as 20 lines
/// and drew nothing after a bare "20.". These tests measure and draw the real feed label.
@MainActor
@Suite("GoatThreadFeedCore list layout")
struct GoatThreadFeedListLayoutTests {
  private static let itemSpacing: CGFloat = 4

  private func theme(body: CGFloat = 16) -> FeedTheme {
    FeedTheme(
      dark: false,
      colors: ["mdBody": .black],
      body: (body, ceil(body * 1.4375)),
      small: (14, 19),
      headings: [21, 19, 17, 15, 15, 15],
      code: (13, 19)
    )
  }

  private func numbered(_ range: ClosedRange<Int>, text: (Int) -> String = { _ in "Item" }) -> String {
    range.map { "\($0). \(text($0))" }.joined(separator: "\n")
  }

  private func label(_ markdown: String, theme: FeedTheme, width: CGFloat) throws -> FeedTextView {
    let view = FeedMarkdownView()
    view.render(FeedMarkdown.parse(markdown), theme: theme, palette: .assistant(theme))
    view.frame = CGRect(x: 0, y: 0, width: width, height: view.height(for: width))
    view.layoutIfNeeded()
    try #require(view.subviews.count == 1)
    return try #require(view.subviews.first as? FeedTextView)
  }

  private func expectedHeight(items: Int, theme: FeedTheme) -> CGFloat {
    CGFloat(items) * theme.body.line + CGFloat(items - 1) * Self.itemSpacing
  }

  /// True when the label draws anything inside `rect` (label coordinates).
  private func drawsInk(_ label: UILabel, in rect: CGRect) throws -> Bool {
    let width = Int(rect.width), height = Int(rect.height)
    var pixels = [UInt8](repeating: 0, count: width * height * 4)
    let drawn = pixels.withUnsafeMutableBytes { buffer -> Bool in
      guard let context = CGContext(
        data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
        space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
      ) else { return false }
      context.translateBy(x: -rect.minX, y: CGFloat(height) + rect.minY)
      context.scaleBy(x: 1, y: -1)
      UIGraphicsPushContext(context)
      label.drawText(in: label.bounds)
      UIGraphicsPopContext()
      return true
    }
    try #require(drawn)
    return stride(from: 3, to: pixels.count, by: 4).contains { pixels[$0] > 0 }
  }

  /// Every item is one line tall and the last item's text (right of its marker column) is on screen.
  private func expectEveryItemShown(
    _ range: ClosedRange<Int>, body: CGFloat = 16, width: CGFloat = 340,
    sourceLocation: SourceLocation = #_sourceLocation
  ) throws {
    let theme = theme(body: body)
    let label = try label(numbered(range), theme: theme, width: width)
    let expected = expectedHeight(items: range.count, theme: theme)
    #expect(abs(label.bounds.height - expected) <= 1,
            "\(range) at \(body)pt measured \(label.bounds.height), needs \(expected)", sourceLocation: sourceLocation)
    let style = try #require(label.attributedText?.attribute(.paragraphStyle, at: 0, effectiveRange: nil) as? NSParagraphStyle)
    let lastLine = CGRect(x: ceil(style.headIndent), y: expected - theme.body.line,
                          width: width - ceil(style.headIndent), height: theme.body.line)
    #expect(try drawsInk(label, in: lastLine), "\(range) at \(body)pt does not draw its last item", sourceLocation: sourceLocation)
  }

  @Test("A 40-item numbered list shows every item past 19")
  func fortyItems() throws {
    try expectEveryItemShown(1...40)
  }

  @Test("Three- and four-digit markers keep their items", arguments: [1...120, 95...140, 990...1010, 9_995...10_005])
  func wideMarkers(range: ClosedRange<Int>) throws {
    try expectEveryItemShown(range)
  }

  @Test("Large text sizes keep every item", arguments: [20, 28, 40, 53] as [CGFloat])
  func largeText(body: CGFloat) throws {
    try expectEveryItemShown(1...40, body: body)
    try expectEveryItemShown(98...102, body: body)
  }

  @Test("Bullets keep their items at large text sizes", arguments: [16, 28, 40, 53] as [CGFloat])
  func bullets(body: CGFloat) throws {
    let theme = theme(body: body)
    let label = try label(Array(repeating: "- Item", count: 12).joined(separator: "\n"), theme: theme, width: 340)
    #expect(abs(label.bounds.height - expectedHeight(items: 12, theme: theme)) <= 1)
  }

  @Test("Short lists keep the 22pt column and one list shares one column")
  func columnWidth() throws {
    let theme = theme()
    func columns(_ markdown: String) throws -> Set<CGFloat> {
      let text = try #require(try label(markdown, theme: theme, width: 340).attributedText)
      var found = Set<CGFloat>()
      text.enumerateAttribute(.paragraphStyle, in: NSRange(location: 0, length: text.length)) { value, _, _ in
        if let style = value as? NSParagraphStyle { found.insert(style.headIndent) }
      }
      return found
    }
    #expect(try columns(numbered(1...9)) == [22])
    #expect(try columns("- One\n- Two") == [22])
    let mixed = try columns(numbered(1...10))
    #expect(mixed.count == 1)
    #expect(try #require(mixed.first) > 22)
  }

  @Test("A tab inside an item does not drop the rest of the list")
  func tabInsideItem() throws {
    let theme = theme()
    let label = try label(numbered(1...12) { "Key\tValue \($0)" }, theme: theme, width: 340)
    #expect(abs(label.bounds.height - expectedHeight(items: 12, theme: theme)) <= 1)
  }

  @Test("A marker wider than the row still shows every item")
  func markerWiderThanRow() throws {
    let theme = theme(body: 53)
    let label = try label(numbered(999_999_990...999_999_994), theme: theme, width: 240)
    // Each item needs at least one line for its marker and one for its text.
    #expect(label.bounds.height >= 10 * theme.body.line)
  }
}
#endif
