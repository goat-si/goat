#if !canImport(ExpoModulesCore)
import UIKit

/// Catalyst runner, linked with the existing view harness by run-interactions.sh.
@main
enum FeedInteractionTests {
  static func main() {
    let feed = makeFeed(height: 330)
    feed.setContentInsets(top: 45, bottom: 33)
    func rows(_ prefix: String) -> String {
      (0..<32).map { index in
        let text = String(repeating: "Test words ", count: index % 12 + 1)
        return #"{"id":"\#(prefix)\#(index)","kind":"assistant","text":{"base":0,"value":"\#(text)"}}"#
      }.joined(separator: ",")
    }
    let list = feed.collectionView
    feed.apply(batch(0, 1, #"{"op":"resetWindow","rows":[\#(rows("a"))]}"#))
    check(atBottom(feed), "initial pin")
    feed.scrollToRow("a0", position: "top", animated: false)
    list.contentOffset.y += 12
    list.layoutIfNeeded()
    func viewportY() -> CGFloat {
      let path = IndexPath(item: feed.model.position(of: "a0")!, section: 0)
      return list.layoutAttributesForItem(at: path)!.frame.minY - list.contentOffset.y
    }
    let top = viewportY()
    check(abs(top - 33) < 1, "partially visible row under inset")
    let message = visibleCell(feed, "a0")
    check(message?.accessibilityIdentifier == "thread-feed-row-a0", "message tag")
    check(message?.interactions.contains { $0 is UIContextMenuInteraction } == true, "message context menu")
    feed.apply(batch(1, 2, #"{"op":"insert","afterId":null,"rows":[\#(rows("b"))]}"#))
    list.layoutIfNeeded()
    check(abs(viewportY() - top) < 1, "prepend moved anchor from \(top) to \(viewportY())")
    feed.apply(batch(2, 3, #"{"op":"resetWindow","rows":[\#(rows("c")),\#(rows("b")),\#(rows("a"))]}"#))
    list.layoutIfNeeded()
    check(abs(viewportY() - top) < 1, "reset moved anchor from \(top) to \(viewportY())")
    feed.scrollToBottom(animated: false)
    feed.apply(batch(3, 4, #"{"op":"insert","afterId":null,"rows":[\#(rows("d"))]}"#))
    check(atBottom(feed), "pinned prepend follows tail")

    let labels = makeFeed(height: 1000)
    let title = String(repeating: "Long title 긴 제목 ", count: 6)
    labels.apply(batch(0, 1, #"{"op":"resetWindow","rows":[{"kind":"reasoning","id":"r","label":"\#(title)","collapsed":true}]}"#))
    if let cell = visibleCell(labels, "r") as? FeedReasoningCell {
      check(cell.accessibilityIdentifier == "thread-feed-row-r", "reasoning tag")
      check(cell.contentHeight(width: 140) > cell.contentHeight(width: 340), "reasoning title wraps with width")
      let label = allSubviews(cell).compactMap { $0 as? UILabel }.first { $0.text == title }
      check(label?.adjustsFontForContentSizeCategory == true, "header tracks Dynamic Type")
      check(label?.numberOfLines == 0, "no clipped title")
    } else { check(false, "reasoning row must bind") }
    print("Feed interactions \(checks - failures)/\(checks) passed")
    exit(failures == 0 ? 0 : 1)
  }
}
#endif
