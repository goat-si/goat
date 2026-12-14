#if !canImport(ExpoModulesCore)
import UIKit

/// Catalyst runner, linked with the existing view harness by run-interactions.sh.
@main
enum FeedInteractionTests {
  static func main() {
    FeedReducerRegistry.shared.register(TestFeedReducerBackend.make)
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
    feed.setContentInsets(top: 0)
    list.layoutIfNeeded()
    check(abs(viewportY() - top) < 1, "removing paging control after prepend preserves anchor")
    feed.apply(batch(2, 3, #"{"op":"resetWindow","rows":[\#(rows("c")),\#(rows("b")),\#(rows("a"))]}"#))
    list.layoutIfNeeded()
    check(abs(viewportY() - top) < 1, "reset moved anchor from \(top) to \(viewportY())")
    feed.scrollToBottom(animated: false)
    feed.apply(batch(3, 4, #"{"op":"insert","afterId":null,"rows":[\#(rows("d"))]}"#))
    check(atBottom(feed), "pinned prepend follows tail")

    feed.setHistoryMode("earlier")
    feed.scrollToRow("d0", position: "top", animated: false)
    func earlierCount() -> Int { feed.onHistoryEdge.sent.filter { $0["action"] as? String == "earlier" }.count }
    check(earlierCount() == 0, "programmatic jump does not load earlier")
    for _ in 0..<2 {
      feed.scrollViewWillBeginDragging(list)
      feed.scrollViewDidEndDragging(list, willDecelerate: false)
    }
    check(earlierCount() == 1, "one request per top dwell")
    let short = makeFeed()
    short.apply(batch(0, 1, #"{"op":"resetWindow","rows":[{"id":"short","kind":"user","text":{"base":0,"value":"Hello"}}]}"#))
    short.setHistoryMode("earlier")
    check(short.collectionView.refreshControl == nil, "paging owns the top")
    check(short.anchor.pinned, "short feed starts pinned")
    check(short.prepareForHistory()["rowId"] as? String == "short" && !short.anchor.pinned, "manual paging releases pin")
    short.setHistoryMode("refresh")
    short.collectionView.refreshControl?.sendActions(for: .valueChanged)
    check(short.onHistoryEdge.sent.last?["action"] as? String == "refresh", "last page enables pull to refresh")
    let selection = FeedSelectionController()
    selection.message = "Select this text"
    selection.loadViewIfNeeded()
    let editor = selection.view.subviews.compactMap { $0 as? UITextView }.first
    check(editor?.text == selection.message && editor?.isSelectable == true && editor?.isEditable == false,
          "selection sheet uses a read-only, selectable snapshot")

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

    runPerfAndCorrectnessRegressions()

    print("Feed interactions \(checks - failures)/\(checks) passed")
    exit(failures == 0 ? 0 : 1)
  }

  /// Red->Green regressions for native iOS feed hot paths and Phase-A audit invariants.
  static func runPerfAndCorrectnessRegressions() {
    // 1. Custom O(log N) vertical layout (not O(N) UICollectionViewCompositionalLayout).
    do {
      let feed = makeFeed()
      check(!(feed.collectionView.collectionViewLayout is UICollectionViewCompositionalLayout),
            "feed uses custom O(log N) vertical layout instead of CompositionalLayout")
    }

    // 2. Streaming appendText on assistant row with footer must NOT destroy/recreate UIButtons,
    //    must keep row text fresh, and must keep same-line bubble widening working for FeedUserCell.
    do {
      let feed = makeFeed()
      feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[{"id":"u","kind":"user","text":{"base":0,"value":"Hi"},"meta":"10:40","actions":[{"id":"copy","label":"Copy","symbol":"doc.on.doc"}]},{"id":"a","kind":"assistant","text":{"base":0,"value":"Start"},"meta":"10:41","actions":[{"id":"copy","label":"Copy","symbol":"doc.on.doc"},{"id":"fork","label":"Fork","symbol":"arrow.triangle.branch"}]}]}"#))
      feed.collectionView.layoutIfNeeded()
      let assistantCell = visibleCell(feed, "a") as? FeedAssistantCell
      let initialButtons = assistantCell.map { allSubviews($0).compactMap { $0 as? UIButton } } ?? []
      check(initialButtons.count == 2, "assistant starts with 2 footer buttons")
      let userCell = visibleCell(feed, "u") as? FeedUserCell
      let userBubble = userCell?.contentView.subviews.first { $0.layer.cornerRadius == 18 }
      let initialUserBubbleW = userBubble?.frame.width ?? 0
      feed.apply(batch(1, 2, #"{"op":"appendText","id":"a","lane":"text","offset":5,"text":" more","base":0}"#))
      feed.apply(batch(2, 3, #"{"op":"appendText","id":"u","lane":"text","offset":2,"text":" wider user text","base":0}"#))
      feed.collectionView.layoutIfNeeded()
      let afterButtons = assistantCell.map { allSubviews($0).compactMap { $0 as? UIButton } } ?? []
      check(afterButtons.count == 2 && afterButtons[0] === initialButtons[0] && afterButtons[1] === initialButtons[1],
            "streaming append preserves footer UIButton instances without churn")
      check(assistantCell?.row?.text?.value == "Start more", "assistant cell.row stays synced on stream")
      check(userCell?.row?.text?.value == "Hi wider user text", "user cell.row stays synced on stream")
      let widenedUserBubbleW = userBubble?.frame.width ?? 0
      check(widenedUserBubbleW > initialUserBubbleW + 20,
            "same-line user streaming widens bubble: \(initialUserBubbleW) -> \(widenedUserBubbleW)")
      // Footer button action still dispatches properly after reuse/update.
      afterButtons.last?.sendActions(for: .touchUpInside)
      check(feed.onRowAction.sent.last?["actionId"] as? String == "fork", "reused footer button fires fork action")
    }

    // 3. FeedToolCell.updateText must update cell.row so cell.row.output stays current (Phase-A P1 #2).
    do {
      let feed = makeFeed()
      feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[{"id":"t1","kind":"tool","title":"build","status":"running","collapsed":false,"output":{"base":0,"value":"line1"}}]}"#))
      feed.collectionView.layoutIfNeeded()
      feed.apply(batch(1, 2, #"{"op":"appendText","id":"t1","lane":"output","offset":5,"text":"\nline2","base":0}"#))
      feed.collectionView.layoutIfNeeded()
      let toolCell = visibleCell(feed, "t1") as? FeedToolCell
      check(toolCell?.row?.output?.value == "line1\nline2",
            "tool cell.row updates on streamed output: \(String(describing: toolCell?.row?.output?.value))")
    }

    // 4. FeedCodeBlockView uses manual layout (no nested UIStackView Auto Layout) and preserves intrinsicContentSize in FeedApprovalCell.
    do {
      let feed = makeFeed(height: 1200)
      feed.apply(batch(0, 1, ##"{"op":"insert","afterId":null,"rows":[{"id":"c1","kind":"assistant","text":{"base":0,"value":"```swift\nlet a = 1\nlet b = 2\n```"}},{"id":"ap1","kind":"approval","requestId":"req_c","title":"Run command","command":"echo hello\necho world","decisions":["accept","decline"],"labels":["Approve","Decline"]}]}"##))
      feed.collectionView.layoutIfNeeded()
      if let assistant = visibleCell(feed, "c1") {
        let codeBlock = allSubviews(assistant).compactMap { $0 as? FeedCodeBlockView }.first
        check(codeBlock != nil, "assistant renders FeedCodeBlockView")
        check(codeBlock.map { allSubviews($0).contains { $0 is UIStackView } == false } ?? false,
              "FeedCodeBlockView uses manual layout without nested UIStackView")
        check((codeBlock?.frame.height ?? 0) > 60, "FeedCodeBlockView has positive height: \(codeBlock?.frame.height ?? 0)")
      } else { check(false, "c1 cell must bind") }
      if let approval = visibleCell(feed, "ap1") {
        let codeBlock = allSubviews(approval).compactMap { $0 as? FeedCodeBlockView }.first
        check((codeBlock?.frame.height ?? 0) > 60,
              "FeedApprovalCell command FeedCodeBlockView does not collapse in UIStackView: \(codeBlock?.frame.height ?? 0)")
      } else { check(false, "ap1 cell must bind") }
    }

    // 5. Toggle expand/collapse shifts sibling cells below without overlap (Phase-A P0 #2 + P1 #1).
    do {
      let feed = makeFeed(height: 800)
      feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[{"id":"r1","kind":"reasoning","label":"Thinking","collapsed":true,"text":{"base":0,"value":"Line 1\n\nLine 2\n\nLine 3\n\nLine 4"}},{"id":"after","kind":"assistant","text":{"base":0,"value":"Follow-up"}}]}"#))
      feed.collectionView.layoutIfNeeded()
      let yCollapsed = visibleCell(feed, "after")?.frame.minY ?? 0
      if let row = feed.model.row(id: "r1") {
        feed.toggle(row: row, collapsed: false)
        feed.collectionView.layoutIfNeeded()
      }
      let r1Expanded = visibleCell(feed, "r1")?.frame ?? .zero
      let afterExpanded = visibleCell(feed, "after")?.frame ?? .zero
      check(afterExpanded.minY > yCollapsed + 40, "expanding reasoning shifts sibling down: \(yCollapsed) -> \(afterExpanded.minY)")
      check(afterExpanded.minY >= r1Expanded.maxY - 0.5, "no overlap after toggle expand: r1.maxY=\(r1Expanded.maxY), after.minY=\(afterExpanded.minY)")
    }

    // 6. ExactRowID Hashable consistency between Swift native String and bridged NSString (Phase-A P0 #6).
    do {
      let swiftStr = "caf\u{00E9}-row-1"
      let bridgedStr = (NSString(string: swiftStr) as String)
      let a = ExactRowID(swiftStr)
      let b = ExactRowID(bridgedStr)
      check(a == b && a.hashValue == b.hashValue, "ExactRowID hash/equality consistent across native and bridged NSString")
      let nfd = ExactRowID("cafe\u{0301}-row-1")
      check(a != nfd, "ExactRowID distinguishes NFC and NFD")
    }

    // 7. Off-screen streaming while unpinned + scrollToBottom lands at true updated tail (Phase-A P1 #6).
    do {
      let feed = makeFeed(height: 400)
      var rows: [String] = []
      for i in 0..<40 {
        rows.append(#"{"id":"os\#(i)","kind":"assistant","text":{"base":0,"value":"Row \#(i) initial text."}}"#)
      }
      feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[\#(rows.joined(separator: ","))]}"#))
      feed.collectionView.layoutIfNeeded()
      _ = feed.scrollToRow("os0", position: "top", animated: false)
      feed.collectionView.layoutIfNeeded()
      check(!feed.anchor.pinned, "unpinned after scrollToRow")
      let lane = feed.model.row(id: "os39")!.text!
      var offset = lane.base + lane.value.utf16.count
      var rev = 1
      for i in 0..<25 {
        let chunk = "\n\nNew streamed paragraph \(i) with enough text to add significant height."
        let escaped = chunk.replacingOccurrences(of: "\n", with: "\\n")
        feed.apply(batch(rev, rev + 1, #"{"op":"appendText","id":"os39","lane":"text","offset":\#(offset),"text":"\#(escaped)","base":0}"#))
        rev += 1
        offset += chunk.utf16.count
      }
      feed.scrollToBottom(animated: false)
      feed.collectionView.layoutIfNeeded()
      check(atBottom(feed), "scrollToBottom lands at true bottom after large off-screen tail growth")
      check(visibleCell(feed, "os39") != nil, "tail row is visible after scrollToBottom")
    }

    // 8. MarkdownCache.append CRLF chunk-boundary parity (\r + \n\n and \r\r\n) + CJK/fence parity (Phase-A P0 #5).
    do {
      let samples = [
        "First line\r\n\r\nSecond **한글** line\r\r\nThird\r\n```swift\nlet x = 1\r\n```\r\n\r\nTail",
        "Line A\r\nLine B\r\r\n\r\n> Quote\r\n\r\n- item 1\r\n- item 2",
      ]
      for full in samples {
        // Test both grapheme-by-grapheme ("\r" + "\r\n") and scalar-by-scalar ("\r" + "\n") chunk splits.
        for pieces in [full.map(String.init), full.unicodeScalars.map(String.init)] {
          var cache = MarkdownCache()
          var acc = ""
          for piece in pieces {
            acc.append(piece)
            cache.append(piece)
            let expected = FeedMarkdown.parse(acc)
            if cache.blocks != expected {
              check(false, "MarkdownCache.append diverged on CRLF boundary at len \(acc.count)")
              break
            }
          }
          check(cache.blocks == FeedMarkdown.parse(full), "MarkdownCache.append exact final parity on CRLF/CJK/fence")
        }
      }
    }

    // 9. FeedCodeBlockView wide CJK line computes horizontal scroll contentSize > bounds width (Phase-A P0 #3).
    do {
      let theme = FeedTheme.decode(themeJSON())!
      let codeView = FeedCodeBlockView(frame: CGRect(x: 0, y: 0, width: 220, height: 100))
      let wideCJK = "// 아주 긴 한글 주석이 가로 스크롤 영역을 넘어가야 합니다 테스트 1234567890"
      codeView.render(lang: "swift", code: wideCJK, theme: theme, palette: .assistant(theme))
      codeView.layoutIfNeeded()
      check(codeView.scroll.contentSize.width > codeView.scroll.bounds.width + 40,
            "FeedCodeBlockView preserves horizontal scroll width for wide CJK line: \(codeView.scroll.contentSize.width) vs \(codeView.scroll.bounds.width)")
    }

    // 10. Auto Layout cells under FeedCollectionViewLayout preserve exact width & positive height, plus empty->non-empty->empty.
    do {
      let feed = makeFeed(height: 1600)
      feed.setContentPadding(left: 24, right: 20)
      feed.apply(batch(0, 1, #"{"op":"resetWindow","rows":[{"id":"st","kind":"status","tone":"warning","text":{"base":0,"value":"A long status message that must wrap cleanly across multiple lines inside the padded column width without unwrapping horizontally."}},{"id":"sep","kind":"separator","label":"Today"},{"id":"df","kind":"diff","path":"apps/mobile/modules/goat-thread-feed/ios/FeedCollectionViewLayout.swift","additions":120,"deletions":5,"turnId":"t1"}]}"#))
      feed.collectionView.layoutIfNeeded()
      let expectedW: CGFloat = 390 - (24 - 16) - (20 - 16) // 378
      for id in ["st", "sep", "df"] {
        let cell = visibleCell(feed, id)
        check(abs((cell?.frame.width ?? 0) - expectedW) < 0.5,
              "Auto Layout cell \(id) matches exact padded itemWidth \(expectedW): \(String(describing: cell?.frame.width))")
        check((cell?.frame.height ?? 0) > 15, "Auto Layout cell \(id) has non-collapsed height: \(String(describing: cell?.frame.height))")
      }
      // Empty -> non-empty -> empty safety
      feed.apply(batch(1, 2, #"{"op":"resetWindow","rows":[]}"#))
      feed.collectionView.layoutIfNeeded()
      check(feed.collectionView.numberOfItems(inSection: 0) == 0 && feed.collectionView.contentSize.height == 0,
            "reset to empty clears contentSize cleanly")
    }

    // 11. Interior height change invalidates previously visited tail items beyond maxVisible+16 (Phase-C P0 #1).
    do {
      let feed = makeFeed(height: 400)
      var rows: [String] = []
      for i in 0..<60 {
        if i == 5 {
          rows.append(#"{"id":"mid5","kind":"reasoning","label":"Reasoning 5","collapsed":true,"text":{"base":0,"value":"Para 1\n\nPara 2\n\nPara 3\n\nPara 4\n\nPara 5\n\nPara 6"}}"#)
        } else {
          rows.append(#"{"id":"mid\#(i)","kind":"assistant","text":{"base":0,"value":"Row \#(i) body text."}}"#)
        }
      }
      feed.apply(batch(0, 1, #"{"op":"resetWindow","rows":[\#(rows.joined(separator: ","))]}"#))
      feed.collectionView.layoutIfNeeded()
      // Visit mid5 first so rows around mid5 settle their true measured heights, then visit mid59 to cache tail attributes.
      _ = feed.scrollToRow("mid5", position: "top", animated: false)
      feed.collectionView.layoutIfNeeded()
      feed.scrollToBottom(animated: false)
      feed.collectionView.layoutIfNeeded()
      let tailBeforeY = visibleCell(feed, "mid59")?.frame.minY ?? 0
      _ = feed.scrollToRow("mid5", position: "top", animated: false)
      feed.collectionView.layoutIfNeeded()
      if let row5 = feed.model.row(id: "mid5") {
        feed.toggle(row: row5, collapsed: false)
        feed.collectionView.layoutIfNeeded()
      }
      feed.scrollToBottom(animated: false)
      feed.collectionView.layoutIfNeeded()
      let c58 = visibleCell(feed, "mid58")?.frame ?? .zero
      let c59 = visibleCell(feed, "mid59")?.frame ?? .zero
      check(c59.minY > tailBeforeY + 40, "expanding interior row shifts far tail minY: \(tailBeforeY) -> \(c59.minY)")
      check(c59.minY >= c58.maxY - 0.5, "no overlap at far tail after interior expand: \(c58.maxY) vs \(c59.minY)")
      check(atBottom(feed), "still lands cleanly at bottom after interior expand")
    }

    // 12. Mixed structural insert + appendText targeting off-screen row mounting in same batch must NOT double-append (Phase-C P0 #2).
    do {
      let feed = makeFeed(height: 300)
      var rows: [String] = []
      for i in 0..<30 {
        rows.append(#"{"id":"mix\#(i)","kind":"assistant","text":{"base":0,"value":"Old \#(i)"}}"#)
      }
      feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[\#(rows.joined(separator: ","))]}"#))
      feed.collectionView.layoutIfNeeded()
      // Remove rows 1..29 so mix0 (which was off-screen and had no markdownCache yet) becomes visible in the SAME batch that appends to mix0!
      let removeIds = (1..<30).map { "\"mix\($0)\"" }.joined(separator: ",")
      let offset = "Old 0".utf16.count
      feed.apply(batch(1, 2, #"{"op":"remove","ids":[\#(removeIds)]},{"op":"appendText","id":"mix0","lane":"text","offset":\#(offset),"text":" + once","base":0}"#))
      feed.collectionView.layoutIfNeeded()
      let cell0 = visibleCell(feed, "mix0") as? FeedAssistantCell
      let renderedText = cell0?.body.rendered.compactMap { block -> String? in
        if case .paragraph(let runs) = block { return runs.map(\.text).joined() }
        return nil
      }.joined() ?? ""
      check(renderedText == "Old 0 + once", "mixed structural+appendText must not double-append: got \(renderedText)")
    }

    // 13. Small initial tail append (<= 32 rows) clears snapToBottomOnNextPrepare so unpinned reader is never yanked later (Phase-C P1).
    do {
      let feed = makeFeed(height: 300)
      var rows: [String] = []
      for i in 0..<24 {
        rows.append(#"{"id":"sm\#(i)","kind":"assistant","text":{"base":0,"value":"Small initial row \#(i) with extra words to scroll."}}"#)
      }
      feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[\#(rows.joined(separator: ","))]}"#))
      feed.collectionView.layoutIfNeeded()
      check(atBottom(feed), "small initial insert pins to bottom")
      _ = feed.scrollToRow("sm0", position: "top", animated: false)
      feed.collectionView.layoutIfNeeded()
      check(!feed.anchor.pinned, "unpinned at sm0")
      // Trigger rebuildAll via removing a tail row; reader must remain at sm0, NOT yank to bottom!
      feed.apply(batch(1, 2, #"{"op":"remove","ids":["sm23"]}"#))
      feed.collectionView.layoutIfNeeded()
      check(!atBottom(feed) && visibleCell(feed, "sm0") != nil,
            "unpinned reader stays at sm0 after rebuildAll following small initial append")
    }
  }
}
#endif
