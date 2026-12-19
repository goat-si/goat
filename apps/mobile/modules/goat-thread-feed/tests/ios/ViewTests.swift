import UIKit
import WebKit

private let themeRoles = FeedTheme.requiredRoles

func themeJSON() -> String {
  let colors = themeRoles.map { "\"\($0)\":\"#808080\"" }.joined(separator: ",")
  return "{\"scheme\":\"dark\",\"colors\":{\(colors)},\"typography\":{\"body\":{\"fontSize\":16,\"lineHeight\":23},\"small\":{\"fontSize\":14,\"lineHeight\":19},\"headings\":[21,19,17,15,15,15],\"code\":{\"fontSize\":13,\"lineHeight\":19}}}"
}

func batch(_ from: Int, _ to: Int, _ ops: String) -> JSONValue {
  JSONValue.parse(Data("{\"fromRevision\":\(from),\"revision\":\(to),\"hasMore\":false,\"ops\":[\(ops)]}".utf8))!
}

func makeFeed(height: CGFloat = 640) -> GoatThreadFeedView {
  let feed = GoatThreadFeedView(appContext: nil)
  feed.frame = CGRect(x: 0, y: 0, width: 390, height: height)
  feed.setThemeJson(themeJSON())
  feed.layoutIfNeeded()
  return feed
}

func visibleCell(_ feed: GoatThreadFeedView, _ id: String) -> FeedCell? {
  feed.collectionView.layoutIfNeeded()
  guard let position = feed.model.position(of: id) else { return nil }
  return feed.collectionView.cellForItem(at: IndexPath(item: position, section: 0)) as? FeedCell
}

func atBottom(_ feed: GoatThreadFeedView) -> Bool {
  let view = feed.collectionView
  let bottom = max(0, view.contentSize.height - view.bounds.height + view.contentInset.bottom)
  return abs(view.contentOffset.y - bottom) <= 1
}

/// IMG_3454: a tap near the transparent thread header lands on the status bar, and UIKit's status-bar
/// scroll-to-top threw a long pinned chat to its oldest row. UIKit only does that for a scroll view whose
/// scrollsToTop is on and whose delegate does not refuse it; the feed must be neither.
private func checkStatusBarTapKeepsReadingPosition() {
  let feed = makeFeed(height: 480)
  feed.setContentInsets(top: 118, bottom: 90)
  let rows = (0..<40).map { index in
    #"{"id":"s\#(index)","kind":"assistant","text":{"base":0,"value":"\#(String(repeating: "Long thread words ", count: 6))"}}"#
  }.joined(separator: ",")
  feed.apply(batch(0, 1, #"{"op":"resetWindow","rows":[\#(rows)]}"#))
  let view = feed.collectionView
  view.layoutIfNeeded()
  check(atBottom(feed), "long feed rests on its newest row")
  let statusBarScrollsFeed = view.scrollsToTop && (view.delegate?.scrollViewShouldScrollToTop?(view) ?? true)
  check(!statusBarScrollsFeed, "a status-bar tap must not scroll the chat feed to its oldest row")
}

private func checkShortFeedInsets() {
  let feed = makeFeed()
  let view = feed.collectionView
  let first = #"{"op":"resetWindow","rows":[{"id":"day","kind":"separator","label":"Today"},{"id":"u","kind":"user","text":{"base":0,"value":"Hi"}}]}"#
  func checkRows(_ top: CGFloat, _ stage: String) {
    view.layoutIfNeeded()
    check(view.contentSize.height < view.bounds.height - top - view.contentInset.bottom, "\(stage) fits")
    check(abs(view.contentOffset.y + top) < 0.5, "\(stage) offset \(view.contentOffset.y), expected \(-top)")
    for id in ["day", "u"] {
      guard let cell = visibleCell(feed, id) else {
        check(false, "\(stage) missing \(id)")
        continue
      }
      let y = cell.convert(cell.bounds, to: feed).minY
      check(y >= top, "\(stage) \(id) starts at \(y), header ends at \(top)")
    }
  }

  // A late measurement must move rows already on screen, even though the logical anchor stays zero.
  feed.apply(batch(0, 1, first))
  check(view.contentOffset.y == 0, "without a header the first row rests at zero")
  feed.setContentInsets(top: 118)
  checkRows(118, "late header")
  feed.apply(batch(1, 2, #"{"op":"resetWindow","rows":[]}"#))
  feed.setContentInsets(top: 96)
  check(view.contentOffset.y == -96, "empty window follows the header")
  feed.apply(batch(2, 3, first))
  checkRows(96, "first send while thinking")
  feed.apply(batch(3, 4, #"{"op":"insert","afterId":"u","rows":[{"id":"a","kind":"assistant","text":{"base":0,"value":"H"}}]}"#))
  feed.apply(batch(4, 5, #"{"op":"appendText","id":"a","lane":"text","offset":1,"text":"ello","base":0}"#))
  check(feed.model.row(id: "a")?.text?.value == "Hello", "first reply streamed")
  feed.setContentInsets(bottom: 240)
  checkRows(96, "keyboard open")
  feed.setContentInsets(bottom: 0)
  checkRows(96, "keyboard dismissed")
  feed.frame.size = CGSize(width: 640, height: 390)
  feed.layoutIfNeeded()
  feed.setContentInsets(top: 44)
  checkRows(44, "rotated")
  feed.apply(batch(5, 6, first))
  checkRows(44, "short reset")
}

private func checkFormulaReentry() {
  let scroll = FeedCollectionView(frame: CGRect(x: 0, y: 0, width: 320, height: 200),
                                  collectionViewLayout: UICollectionViewFlowLayout())
  let tall = UIView(frame: CGRect(x: 0, y: 0, width: 320, height: 900))
  scroll.addSubview(tall)
  let label = FeedTextView()
  label.frame = CGRect(x: 0, y: 30, width: 300, height: 40)
  tall.addSubview(label)
  label.formulaRow = ExactRowID("formula")
  let original = FeedFormulaTarget(label)
  scroll.bounds.origin.y = 500
  check(original.visible(in: scroll) == nil, "offscreen formula defers instead of rendering")
  check(scroll.retryFormulaPaints() == 0, "no redraw while away")
  scroll.bounds.origin.y = 0
  check(scroll.retryFormulaPaints() == 1, "retained label retries on reentry")
  check(scroll.retryFormulaPaints() == 0, "visible binding retries only once")
  scroll.bounds.origin.y = 500
  _ = original.visible(in: scroll)
  label.formulaVersion &+= 1
  scroll.bounds.origin.y = 0
  check(scroll.retryFormulaPaints() == 0, "stale completion cannot repaint a replacement")
}

private func checkVisibleRangeDeltaCoalescing() {
  let feed = makeFeed()
  let initial = #"{"op":"resetWindow","rows":[{"id":"u","kind":"user","text":{"base":0,"value":"Hi"}},{"id":"a","kind":"assistant","text":{"base":0,"value":"H"}}]}"#
  feed.apply(batch(0, 1, initial))
  feed.collectionView.layoutIfNeeded()
  let afterInitial = feed.onVisibleRangeChange.sent.count
  check(afterInitial >= 1, "initial window emits visible range")
  check((feed.onVisibleRangeChange.sent.last?["revision"] as? Int) == 1, "initial range tags revision 1")

  // Repeated text-only deltas with an unchanged viewport must not emit extra visible-range bridge events.
  var offset = 1
  for rev in 1..<6 {
    let chunk = "x"
    feed.apply(batch(rev, rev + 1, #"{"op":"appendText","id":"a","lane":"text","offset":\#(offset),"text":"\#(chunk)","base":0}"#))
    feed.collectionView.layoutIfNeeded()
    offset += 1
  }
  check(feed.onVisibleRangeChange.sent.count == afterInitial,
        "text-only deltas with unchanged viewport emit zero extra visible-range events")

  // Structural insertion between existing endpoints clears lastVisibleRange and emits with the new revision.
  feed.apply(batch(6, 7, #"{"op":"insert","afterId":"u","rows":[{"id":"unread-divider","kind":"separator","label":"New"}]}"#))
  feed.collectionView.layoutIfNeeded()
  check(feed.onVisibleRangeChange.sent.count == afterInitial + 1,
        "structural divider insert emits a fresh visible-range event even with identical endpoints")
  check((feed.onVisibleRangeChange.sent.last?["revision"] as? Int) == 7,
        "structural insert visible-range event tags revision 7")
}

private func checkMemoryBoundsAndTeardown() {
  // 1. markdownCaches bounded to <= 128 and purged on memory warning.
  let feed = makeFeed()
  for i in 0..<(GoatThreadFeedCoreView.maxMarkdownCaches + 40) {
    _ = feed.core.markdown(rowId: "md-\(i)", text: "Paragraph **\(i)** with www.example.com")
  }
  check(feed.core.markdownCacheCountForTesting <= GoatThreadFeedCoreView.maxMarkdownCaches,
        "markdownCaches exceeded bound: \(feed.core.markdownCacheCountForTesting)")

  // 2. FeedCollectionViewLayout cachedHeights bounded to <= 512, safe across duplicate/invalidated keys, and purged on memory warning.
  let layout = FeedCollectionViewLayout(sideInsets: FeedSideInsets())
  for i in 0..<(FeedCollectionViewLayout.maxCachedHeights * 3) {
    let repeatedId = ExactRowID("repeat-hot")
    layout.invalidateHeight(for: repeatedId)
    layout.updateMeasuredHeight(at: -1, exactId: repeatedId, to: CGFloat(70 + (i % 20)))
  }
  check(layout.cachedHeightCount == 1, "repeated invalidate/remeasure keeps 1 live entry")
  check(layout.cachedHeightOrderCountForTesting <= FeedCollectionViewLayout.maxCachedHeights * 2,
        "order queue compacted under repeated invalidations: \(layout.cachedHeightOrderCountForTesting)")

  // Fresh measurement of a hot key must not be evicted prematurely by its stale earlier order entries.
  let hotKey = ExactRowID("repeat-hot")
  layout.updateMeasuredHeight(at: -1, exactId: hotKey, to: 123)
  for i in 0..<(FeedCollectionViewLayout.maxCachedHeights - 1) {
    layout.updateMeasuredHeight(at: -1, exactId: ExactRowID("fill-\(i)"), to: CGFloat(60 + (i % 40)))
  }
  check(layout.cachedHeight(for: hotKey) == 123, "fresh hot measurement survived fill up to capacity")
  for i in 0..<80 {
    layout.updateMeasuredHeight(at: -1, exactId: ExactRowID("overflow-\(i)"), to: CGFloat(60 + (i % 40)))
  }
  check(layout.cachedHeightCount <= FeedCollectionViewLayout.maxCachedHeights,
        "cachedHeights exceeded bound: \(layout.cachedHeightCount)")
  layout.purgeCachedHeights()
  check(layout.cachedHeightCount == 0, "purgeCachedHeights cleared cachedHeights")

  // Populate feed's own layout cache and trigger didReceiveMemoryWarningNotification.
  feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[{"id":"m1","kind":"assistant","text":{"base":0,"value":"Hello **world**"}}]}"#))
  feed.collectionView.layoutIfNeeded()
  check(feed.core.markdownCacheCountForTesting > 0, "markdown cache populated before warning")
  NotificationCenter.default.post(name: UIApplication.didReceiveMemoryWarningNotification, object: nil)
  check(feed.core.markdownCacheCountForTesting == 0, "memory warning purged markdownCaches")
  check(feed.core.layoutCachedHeightCountForTesting == 0, "memory warning purged layout cachedHeights")

  // 3. deinit tears down live WKWebViews in the pool (hold strong reference so assertions test real torn-down view).
  var retainedWebView: WKWebView?
  do {
    let ephemeral = makeFeed()
    let row = FeedRow(
      id: "web-1",
      kind: .mcpApp,
      text: nil,
      output: nil,
      fields: ["id": .string("web-1"), "kind": .string("mcpApp"), "document": .string("<html><body>ok</body></html>")]
    )
    let webView = ephemeral.webViews.acquire(row)
    check(webView != nil, "webView acquired before deinit")
    check(webView?.navigationDelegate != nil, "webView has navigationDelegate while live")
    retainedWebView = webView
  }
  check(retainedWebView != nil, "webView reference held strongly for teardown check")
  check(retainedWebView?.navigationDelegate == nil, "deinit cleared WKWebView navigationDelegate")
  check(retainedWebView?.uiDelegate == nil, "deinit cleared WKWebView uiDelegate")
  check(retainedWebView?.superview == nil, "deinit detached WKWebView")
  retainedWebView = nil
}

func runViewTests() {
  checkStatusBarTapKeepsReadingPosition()
  checkFormulaReentry()
  checkShortFeedInsets()
  checkVisibleRangeDeltaCoalescing()
  checkMemoryBoundsAndTeardown()
  check(FeedTheme.decode(themeJSON()) != nil, "theme decodes")
  check(FeedTheme.decode(themeJSON().replacingOccurrences(of: "\"#808080\"", with: "\"oklch(0.2 0 0)\"")) == nil,
        "theme refuses colors it cannot draw")

  if let theme = FeedTheme.decode(themeJSON()) {
    var links: [(url: String, image: Bool)] = []
    var formulas: [FeedMathAttachment] = []
    let formula = FeedAttributed.runs(FeedMarkdown.inline("$1/B$"),
      font: theme.font(theme.body.size), line: theme.body.line, palette: .assistant(theme), theme: theme, links: &links, formulas: &formulas)
    let attachment = formula.attribute(.attachment, at: 0, effectiveRange: nil) as? NSTextAttachment
    check((attachment?.bounds.width ?? 0) > 0, "math reserves width before drawing")
    check((attachment?.bounds.height ?? 0) > 0, "math reserves height before drawing")
    let text = FeedAttributed.runs(FeedMarkdown.inline("**수정 `IMG_3390~3392` (#6016)**까지 ~~취소(1)~~도"),
      font: theme.font(theme.body.size), line: theme.body.line, palette: .assistant(theme), theme: theme, links: &links, formulas: &formulas)
    check(formulas.count == 1, "only a formula adds an attachment")
    let expected = "수정 IMG_3390~3392 (#6016)까지 취소(1)도"
    check(text.string == expected, "nested code and Korean particles in attributed text")
    if text.string == expected {
      let paragraph = text.attribute(.paragraphStyle, at: 0, effectiveRange: nil) as? NSParagraphStyle
      check(paragraph?.lineBreakStrategy.contains(.hangulWordPriority) == true, "prefer Korean word boundaries")
      let code = text.attribute(.font, at: 3, effectiveRange: nil) as? UIFont
      check(code?.fontDescriptor.symbolicTraits.contains(.traitMonoSpace) == true, "inline code stays monospaced")
      let strike = (expected as NSString).range(of: "취소").location
      check(text.attribute(.strikethroughStyle, at: strike, effectiveRange: nil) != nil, "strike reaches attributed text")
      check(text.attribute(.strikethroughStyle, at: text.length - 1, effectiveRange: nil) == nil, "particle stays unstyled")
    }
  }

  // Every kind gets its own native cell; nothing hosts React Native views.
  do {
    let feed = makeFeed(height: 3000)
    let rows = [
      #"{"id":"s","kind":"separator","label":"Today"}"#,
      #"{"id":"u","kind":"user","text":{"base":0,"value":"Fix the \u0060stream\u0060"}}"#,
      #"{"id":"r","kind":"reasoning","label":"Thinking","collapsed":false,"text":{"base":0,"value":"Look at **acks**"}}"#,
      ##"{"id":"a","kind":"assistant","text":{"base":0,"value":"# Cause\nThe cursor.\n\n\u0060\u0060\u0060rust\nfn x() {}\n\u0060\u0060\u0060"}}"##,
      #"{"id":"t","kind":"tool","title":"cargo test","status":"done","collapsed":false,"output":{"base":0,"value":"34 passed"}}"#,
      #"{"id":"d","kind":"diff","path":"src/stream.rs","additions":12,"deletions":3,"turnId":"turn_1"}"#,
      #"{"id":"p","kind":"plan","title":"Plan","items":[{"text":"Audit","state":"done"},{"text":"Build","state":"active"}]}"#,
      #"{"id":"ap","kind":"approval","requestId":"req_1","title":"Run git push","command":"git push","decisions":["accept","decline"],"labels":["Approve","Decline"]}"#,
      #"{"id":"sa","kind":"subagent","threadId":"thr_1","title":"Updater lane","status":"running","canSteer":true,"steerLabel":"Steer"}"#,
      #"{"id":"ar","kind":"artifact","artifactId":"art_1","title":"PRD Part 12"}"#,
      #"{"id":"m","kind":"media","items":[{"id":"img1","kind":"image","label":"shot.png"}]}"#,
      #"{"id":"st","kind":"status","tone":"warning","text":{"base":0,"value":"Context compacted"}}"#,
      #"{"id":"b","kind":"botActivity","threadId":"thr_2","title":"Nightly sweep","status":"waiting","machine":"lidge"}"#,
    ]
    let result = feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[\#(rows.joined(separator: ","))]}"#))
    check(result["accepted"] as? Bool == true, "all native kinds insert: \(result)")
    let expected: [String: FeedCell.Type] = [
      "s": FeedSeparatorCell.self, "u": FeedUserCell.self, "r": FeedReasoningCell.self, "a": FeedAssistantCell.self,
      "t": FeedToolCell.self, "d": FeedDiffCell.self, "p": FeedPlanCell.self, "ap": FeedApprovalCell.self,
      "sa": FeedWorkCell.self, "ar": FeedArtifactCell.self, "m": FeedMediaCell.self, "st": FeedStatusCell.self,
      "b": FeedWorkCell.self,
    ]
    for (id, type) in expected {
      let cell = visibleCell(feed, id)
      check(cell.map { Swift.type(of: $0) == type } ?? false, "cell for \(id) is \(type), got \(String(describing: cell))")
      check(cell?.contentView.bounds.height ?? 0 > 0, "cell \(id) self-sizes")
    }
    // Events: an approval button reaches its dispatcher with the request and decision.
    if let approval = visibleCell(feed, "ap") {
      let buttons = allSubviews(approval).compactMap { $0 as? UIButton }
      buttons.first { $0.configuration?.title == "Approve" }?.sendActions(for: .touchUpInside)
      let sent = feed.onApprovalDecision.sent.last
      check(sent?["requestId"] as? String == "req_1" && sent?["decision"] as? String == "accept" && sent?["rowId"] as? String == "ap",
            "approval decision event: \(String(describing: sent))")
    }
    if let subagent = visibleCell(feed, "sa") {
      allSubviews(subagent).compactMap { $0 as? UIButton }.first?.sendActions(for: .touchUpInside)
      check(feed.onSteer.sent.last?["threadId"] as? String == "thr_1", "steer event")
    }
  }

  // Streaming updates the visible cell in place: same cell object, never configured again.
  do {
    let feed = makeFeed()
    feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[{"id":"u","kind":"user","text":{"base":0,"value":"Hi"}},{"id":"a","kind":"assistant","text":{"base":0,"value":"Hel"}}]}"#))
    let cell = visibleCell(feed, "a") as? FeedAssistantCell
    let user = visibleCell(feed, "u")
    let configured = cell?.configureCount ?? -1
    let userConfigured = user?.configureCount ?? -1
    var revision = 1
    var offset = 3
    for chunk in ["lo", " there.", "\n\nSecond paragraph", " grows."] {
      feed.apply(batch(revision, revision + 1, #"{"op":"appendText","id":"a","lane":"text","offset":\#(offset),"text":"\#(chunk.replacingOccurrences(of: "\n", with: "\\n"))","base":0}"#))
      revision += 1
      offset += chunk.utf16.count
    }
    let after = visibleCell(feed, "a") as? FeedAssistantCell
    check(after != nil && after === cell, "tail stays in the same cell instance")
    check(after?.configureCount == configured, "tail cell not reconfigured (\(configured) -> \(after?.configureCount ?? -1))")
    check(visibleCell(feed, "u")?.configureCount == userConfigured, "other rows untouched by streaming")
    check(after?.body.rendered.count == 2, "streamed markdown has two paragraphs: \(after?.body.rendered.count ?? -1)")
    check(after?.body.lastTouched == 1, "an append restyles only the changed block: \(after?.body.lastTouched ?? -1)")

    // A rejected batch leaves the list and model alone.
    let before = feed.collectionView.numberOfItems(inSection: 0)
    let rejected = feed.apply(batch(revision, revision + 1, #"{"op":"insert","afterId":null,"rows":[{"id":"x","kind":"user"}]},{"op":"remove","ids":["nope"]}"#))
    check(rejected["accepted"] as? Bool == false && rejected["reason"] as? String == "unknown_id" && rejected["opIndex"] as? Int == 1,
          "rejection reported: \(rejected)")
    check(feed.collectionView.numberOfItems(inSection: 0) == before && feed.model.revision == revision, "rejection changes nothing")

    // updateItem keeps the cell (reconfigure), remove + insert of the same id reloads it.
    feed.apply(batch(revision, revision + 1, #"{"op":"updateItem","row":{"id":"u","kind":"user","pending":true}}"#))
    revision += 1
    check(visibleCell(feed, "u") === user, "updateItem reconfigures the same cell")

    // The same theme again (a parent re-render) reconfigures nothing; a changed theme reconfigures every row.
    let beforeTheme = visibleCell(feed, "u")?.configureCount ?? -1
    feed.setThemeJson(themeJSON())
    feed.collectionView.layoutIfNeeded()
    check(visibleCell(feed, "u")?.configureCount == beforeTheme, "unchanged theme leaves cells alone")
    feed.setThemeJson(themeJSON().replacingOccurrences(of: "\"scheme\":\"dark\"", with: "\"scheme\":\"light\""))
    feed.collectionView.layoutIfNeeded()
    check((visibleCell(feed, "u")?.configureCount ?? -1) > beforeTheme, "changed theme reconfigures cells")
  }

  // A batch that removes rows and inserts them again (plus a new one) keeps the model order on screen.
  // Row ids may hold colons (activity ids are "visibility:thread:item"): streamed output still reaches the cell.
  // Message footers: the meta text and the actions draw under the message, and a tap reports the action.
  do {
    let feed = makeFeed()
    feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[{"id":"u","kind":"user","text":{"base":0,"value":"Hi"}},{"id":"u2","kind":"user","text":{"base":0,"value":"Hi"},"meta":"10:42","actions":[{"id":"copy","label":"Copy","symbol":"doc.on.doc"},{"id":"edit","label":"Edit"}]},{"id":"a","kind":"assistant","text":{"base":0,"value":"Done"},"meta":"10:43","actions":[{"id":"fork","label":"Fork"}]}]}"#))
    feed.collectionView.layoutIfNeeded()
    let plain = visibleCell(feed, "u")?.frame.height ?? 0
    let withFooter = visibleCell(feed, "u2")
    check((withFooter?.frame.height ?? 0) > plain + 10, "footer adds height: \(plain) -> \(withFooter?.frame.height ?? 0)")
    let labels = withFooter.map { allSubviews($0).compactMap { ($0 as? UILabel)?.text } } ?? []
    check(labels.contains("10:42"), "meta text shown: \(labels)")
    let buttons = withFooter.map { allSubviews($0).compactMap { $0 as? UIButton } } ?? []
    check(buttons.map(\.accessibilityLabel) == ["Copy", "Edit"], "footer buttons in order: \(buttons.map(\.accessibilityLabel))")
    buttons.last?.sendActions(for: .touchUpInside)
    let sent = feed.onRowAction.sent.last
    check(sent?["rowId"] as? String == "u2" && sent?["actionId"] as? String == "edit", "row action event: \(String(describing: sent))")
    let fork = visibleCell(feed, "a").map { allSubviews($0).compactMap { $0 as? UIButton } } ?? []
    fork.first?.sendActions(for: .touchUpInside)
    check(feed.onRowAction.sent.last?["actionId"] as? String == "fork", "assistant footer action")
  }

  do {
    let feed = makeFeed()
    feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[{"id":"local:thr_1:item_1","kind":"tool","title":"cargo test","status":"running","collapsed":false,"output":{"base":0,"value":"run"}}]}"#))
    feed.apply(batch(1, 2, #"{"op":"appendText","id":"local:thr_1:item_1","lane":"output","offset":3,"text":"ning 34 tests","base":0}"#))
    let cell = visibleCell(feed, "local:thr_1:item_1") as? FeedToolCell
    check(cell?.output.text == "running 34 tests", "streamed output on a colon id: \(String(describing: cell?.output.text))")
  }

  // UTF-16 code units vs UTF-8 byte lengths, and ExactRowID byte-exact NFC vs NFD identity in UICollectionView.
  do {
    let feed = makeFeed()
    let nfc = "caf\u{00E9}"
    let nfd = "cafe\u{0301}"
    let initial = "한글 🚀"
    check(initial.utf16.count == 5 && initial.utf8.count == 11, "UTF-16 units (5) differ from UTF-8 bytes (11)")
    let ins = feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[{"id":"\#(nfc)","kind":"assistant","text":{"base":0,"value":"\#(initial)"}},{"id":"\#(nfd)","kind":"assistant","text":{"base":0,"value":"NFD"}}]}"#))
    check(ins["accepted"] as? Bool == true, "NFC and NFD rows insert distinctly: \(ins)")
    let rawIds = listedIds(feed)
    check(rawIds.count == 2 && ExactRowID(rawIds[0]) == ExactRowID(nfc) && ExactRowID(rawIds[1]) == ExactRowID(nfd),
          "diffable data source preserves exact UTF-8 NFC/NFD row IDs: \(rawIds)")
    let badOffset = feed.apply(batch(1, 2, #"{"op":"appendText","id":"\#(nfc)","lane":"text","offset":\#(initial.utf8.count),"text":"!","base":0}"#))
    check(badOffset["accepted"] as? Bool == false && badOffset["reason"] as? String == "offset_mismatch",
          "UTF-8 byte offset rejected when UTF-16 unit offset expected: \(badOffset)")
    let goodOffset = feed.apply(batch(1, 2, #"{"op":"appendText","id":"\#(nfc)","lane":"text","offset":\#(initial.utf16.count),"text":" 끝","base":0}"#))
    check(goodOffset["accepted"] as? Bool == true, "UTF-16 unit offset accepted: \(goodOffset)")
    check(feed.model.row(exactId: ExactRowID(nfc))?.text?.value == "한글 🚀 끝", "NFC row received streamed suffix")
    check(feed.model.row(exactId: ExactRowID(nfd))?.text?.value == "NFD", "NFD row untouched by NFC append")
  }

  do {
    let feed = makeFeed()
    feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[{"id":"A","kind":"user"},{"id":"B","kind":"assistant"}]}"#))
    let result = feed.apply(batch(1, 2, #"{"op":"remove","ids":["A","B"]},{"op":"insert","afterId":null,"rows":[{"id":"A","kind":"user"},{"id":"B","kind":"assistant"},{"id":"I","kind":"separator","label":"New"}]}"#))
    check(result["accepted"] as? Bool == true, "reload batch accepted: \(result)")
    let shown = (0..<feed.collectionView.numberOfItems(inSection: 0)).compactMap {
      (feed.collectionView.dataSource as? UICollectionViewDiffableDataSource<Int, ExactRowID>)?.itemIdentifier(for: IndexPath(item: $0, section: 0))?.raw
    }
    check(shown == feed.model.rows.map(\.id), "list order after reload batch: \(shown) vs \(feed.model.rows.map(\.id))")
  }

  // A row removed and inserted again under the same id is a new row: the visible cell shows the new
  // content, and a new kind gets its own cell class.
  do {
    let feed = makeFeed()
    feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[{"id":"A","kind":"user","text":{"base":0,"value":"old"}},{"id":"B","kind":"user","text":{"base":0,"value":"keep"}}]}"#))
    let result = feed.apply(batch(1, 2, #"{"op":"remove","ids":["A","B"]},{"op":"insert","afterId":null,"rows":[{"id":"A","kind":"user","text":{"base":0,"value":"new"}},{"id":"B","kind":"separator","label":"Today"}]}"#))
    check(result["accepted"] as? Bool == true, "same-id reinsert accepted: \(result)")
    let a = visibleCell(feed, "A")
    check(a?.row?.text?.value == "new", "reinserted row shows its new text: \(String(describing: a?.row?.text?.value))")
    let b = visibleCell(feed, "B")
    check(b.map { Swift.type(of: $0) == FeedSeparatorCell.self } ?? false, "reinserted row with a new kind gets that kind's cell: \(String(describing: b))")
    check(b?.row?.kind == .separator, "reinserted cell holds the new row: \(String(describing: b?.row?.kind))")
  }

  // resetWindow may give a kept id a different kind: that row gets the new kind's cell.
  do {
    let feed = makeFeed()
    feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[{"id":"A","kind":"user","text":{"base":0,"value":"hi"}},{"id":"B","kind":"user","text":{"base":0,"value":"same"}}]}"#))
    let kept = visibleCell(feed, "B")
    let result = feed.apply(batch(1, 2, #"{"op":"resetWindow","rows":[{"id":"A","kind":"separator","label":"Today"},{"id":"B","kind":"user","text":{"base":0,"value":"same again"}}]}"#))
    check(result["accepted"] as? Bool == true, "reset accepted: \(result)")
    let a = visibleCell(feed, "A")
    check(a.map { Swift.type(of: $0) == FeedSeparatorCell.self } ?? false, "reset kind change gets the new cell class: \(String(describing: a))")
    let b = visibleCell(feed, "B")
    check(b === kept && b?.row?.text?.value == "same again", "reset keeps a same-kind cell and configures it again")
  }

  // The tail stays pinned through streaming growth and programmatic offset changes.
  do {
    let feed = makeFeed(height: 400)
    var rows: [String] = []
    for index in 0..<40 { rows.append(#"{"id":"m\#(index)","kind":"assistant","text":{"base":0,"value":"Message \#(index) with enough text to wrap onto a second line in the feed."}}"#) }
    feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[\#(rows.joined(separator: ","))]}"#))
    check(atBottom(feed), "pinned after the first window")
    let tailLane = feed.model.row(id: "m39")!.text!
    var offset = tailLane.base + tailLane.value.utf16.count
    var revision = 1
    for _ in 0..<20 {
      let chunk = " more streamed words"
      feed.apply(batch(revision, revision + 1, #"{"op":"appendText","id":"m39","lane":"text","offset":\#(offset),"text":"\#(chunk)","base":0}"#))
      revision += 1
      offset += chunk.utf16.count
    }
    check(atBottom(feed), "still at the bottom after streaming growth")
    // Not a user scroll (no drag): must not unpin.
    feed.collectionView.setContentOffset(.zero, animated: false)
    check(feed.anchor.pinned, "programmatic offset change keeps the pin")
    feed.apply(batch(revision, revision + 1, #"{"op":"appendText","id":"m39","lane":"text","offset":\#(offset),"text":"!","base":0}"#))
    check(atBottom(feed), "next append returns to the tail")
    // Keyboard: a larger bottom inset keeps the tail visible while pinned.
    feed.setContentInsets(bottom: 300)
    feed.collectionView.layoutIfNeeded()
    let view = feed.collectionView
    check(atBottom(feed), "keyboard inset keeps the tail visible: offset \(view.contentOffset.y) content \(view.contentSize.height) bounds \(view.bounds.height) inset \(view.contentInset.bottom) pinned \(feed.anchor.pinned)")
  }

  // Side padding: the content column takes the caller's padding (the cell keeps its own 16 pt gutter).
  do {
    let feed = makeFeed(height: 400)
    feed.setContentPadding(left: 40, right: 24)
    var rows: [String] = []
    for index in 0..<40 { rows.append(#"{"id":"m\#(index)","kind":"assistant","text":{"base":0,"value":"Message \#(index) with enough text to wrap onto a second line in the feed."}}"#) }
    feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[\#(rows.joined(separator: ","))]}"#))
    feed.collectionView.layoutIfNeeded()
    let cell = visibleCell(feed, "m39")
    check(abs((cell?.frame.minX ?? -1) - 24) < 0.5 && abs((cell?.frame.width ?? -1) - (390 - 24 - 8)) < 0.5,
          "padding left 40 / right 24 insets the cells by 24 / 8: \(String(describing: cell?.frame))")

    // Jump to a row: it becomes visible at the top, the pin releases, and the visible range is reported.
    check(feed.scrollToRow("m5", position: "top", animated: false), "scrollToRow finds a known row")
    check(!feed.scrollToRow("nope", position: "top", animated: false), "scrollToRow refuses an unknown row")
    check(visibleCell(feed, "m5") != nil && !feed.anchor.pinned, "jumped row visible and the tail unpinned")
    let range = feed.onVisibleRangeChange.sent.last
    check(range?["firstRowId"] as? String == "m5", "visible range starts at the jumped row: \(String(describing: range))")
    let jumpTailLane = feed.model.row(id: "m39")!.text!
    let offset = jumpTailLane.base + jumpTailLane.value.utf16.count
    feed.apply(batch(1, 2, #"{"op":"appendText","id":"m39","lane":"text","offset":\#(offset),"text":" more","base":0}"#))
    check(!atBottom(feed) && visibleCell(feed, "m5") != nil, "streaming after a jump leaves the reader in place")
  }

  // A tap on empty feed space (not on a row) is reported; a tap on a row is not.
  do {
    let feed = makeFeed(height: 640)
    feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[{"id":"u","kind":"user","text":{"base":0,"value":"Hi"}}]}"#))
    feed.collectionView.layoutIfNeeded()
    let rowFrame = visibleCell(feed, "u")?.frame ?? .zero
    feed.handleBackgroundTap(at: CGPoint(x: rowFrame.midX, y: rowFrame.midY))
    check(feed.onBackgroundTap.sent.isEmpty, "a tap on a row is not a background tap")
    feed.handleBackgroundTap(at: CGPoint(x: 10, y: rowFrame.maxY + 200))
    check(feed.onBackgroundTap.sent.count == 1, "a tap below the rows is a background tap")
  }

  // At most two live WebViews; the third row shows its restore control.
  do {
    let feed = makeFeed(height: 2400)
    let rows = (1...3).map { #"{"id":"h\#($0)","kind":"htmlRender","uri":"http://127.0.0.1:4100/render/\#($0)","title":"Chart","height":200,"restoreLabel":"Reload"}"# }
    feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[\#(rows.joined(separator: ","))]}"#))
    feed.collectionView.layoutIfNeeded()
    check(feed.webViews.liveRowIds.count == WebViewLru.NORMAL_CAP, "live WebViews capped at 2: \(feed.webViews.liveRowIds)")
    let restoring = (1...3).compactMap { visibleCell(feed, "h\($0)") as? FeedWebViewCell }.filter(\.isShowingRestore)
    check(restoring.count == 1, "one WebView row shows the restore control: \(restoring.count)")
    feed.webViews.setPressure(.background)
    check(feed.webViews.liveRowIds.isEmpty, "background releases every WebView")
    check((1...3).compactMap { visibleCell(feed, "h\($0)") as? FeedWebViewCell }.allSatisfy(\.isShowingRestore), "all rows restorable in background")
  }

  // A killed WebView content process (memory pressure) is not reloaded in a loop: the row shows its restore control.
  do {
    let feed = makeFeed(height: 2400)
    feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[{"id":"h1","kind":"htmlRender","uri":"http://127.0.0.1:4100/render/1","title":"Chart","height":200,"restoreLabel":"Reload"}]}"#))
    feed.collectionView.layoutIfNeeded()
    let cell = visibleCell(feed, "h1") as? FeedWebViewCell
    let webView = cell.flatMap { allSubviews($0).compactMap { $0 as? WKWebView }.first }
    check(webView != nil, "html render row hosts a live WebView")
    if let webView { feed.webViews.webViewWebContentProcessDidTerminate(webView) }
    check(!feed.webViews.liveRowIds.contains("h1"), "terminated WebView leaves the pool: \(feed.webViews.liveRowIds)")
    check(cell?.isShowingRestore == true, "terminated WebView row shows the restore control")
  }

  // Links route to typed events: web links, file paths and images.
  // (Link classification runs on the shared fixture in FeedCoreTests.)

  measureStreaming()
  checkCatchUpBatch()
}

func allSubviews(_ view: UIView) -> [UIView] { view.subviews + view.subviews.flatMap(allSubviews) }

private func statusRows(_ prefix: String, _ count: Int) -> [String] {
  (0..<count).map { #"{"id":"\#(prefix)\#($0)","kind":"status","tone":"info","text":{"base":0,"value":"row \#($0)"}}"# }
}

/// A return from the background hands the feed one catch-up batch: rows that arrived meanwhile land between the
/// rows it holds, some are removed and some reloaded. The list must end in the model's order, and the main-thread
/// cost of that batch is reported (the list update used to insert row by row, O(rows x inserts)).
func checkCatchUpBatch() {
  let held = 3000
  let feed = makeFeed()
  feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[\#(statusRows("h", held).joined(separator: ","))]}"#))
  var ops: [String] = []
  // A new row after every third held row, the last 200 held rows removed, 50 rows reloaded (removed and inserted again).
  for index in stride(from: 0, to: held - 200, by: 3) {
    let row = statusRows("n\(index)-", 1)[0]
    ops.append(#"{"op":"insert","afterId":"h\#(index)","rows":[\#(row)]}"#)
  }
  ops.append(#"{"op":"remove","ids":[\#((held - 200..<held).map { "\"h\($0)\"" }.joined(separator: ","))]}"#)
  ops.append(#"{"op":"remove","ids":[\#((1000..<1050).map { "\"h\($0)\"" }.joined(separator: ","))]}"#)
  ops.append(#"{"op":"insert","afterId":"h999","rows":[\#((1000..<1050).map { #"{"id":"h\#($0)","kind":"separator","label":"again \#($0)"}"# }.joined(separator: ","))]}"#)
  let decoded = batch(1, 2, ops.joined(separator: ","))
  let start = DispatchTime.now().uptimeNanoseconds
  let result = feed.apply(decoded)
  feed.collectionView.layoutIfNeeded()
  let elapsed = Double(DispatchTime.now().uptimeNanoseconds - start) / 1_000_000
  check(result["accepted"] as? Bool == true, "catch-up batch applies: \(result)")
  let modelIds = feed.model.rows.map(\.id)
  check(feed.collectionView.numberOfItems(inSection: 0) == modelIds.count, "list holds every model row")
  check(listedIds(feed) == modelIds, "list order equals model order after the catch-up batch")
  let reloaded = visibleCellFor(feed, "h1000")
  check(reloaded is FeedSeparatorCell, "a reloaded row gets its new kind's cell: \(String(describing: reloaded))")
  print(String(format: "catch-up batch (%d held rows, %d ops): %.1f ms on the main thread", held, ops.count, elapsed))

  // A reload that moves its row (removed, then inserted again elsewhere in the same batch) is the batch's only
  // structural change: the list still takes the model's order (fixture "insert after, remove, reinsert", step 3).
  let moved = makeFeed()
  moved.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[{"id":"u1","kind":"user","text":{"base":0,"value":"q"}},{"id":"st1","kind":"status","tone":"info","text":{"base":0,"value":"s"}},{"id":"a1","kind":"assistant","text":{"base":0,"value":"a"}}]}"#))
  let movedResult = moved.apply(batch(1, 2, #"{"op":"remove","ids":["a1"]},{"op":"insert","afterId":null,"rows":[{"id":"a1","kind":"assistant","text":{"base":0,"value":"a"}}]}"#))
  check(movedResult["accepted"] as? Bool == true, "moving reload applies: \(movedResult)")
  check(listedIds(moved) == ["a1", "u1", "st1"], "a moved reload takes its new position: \(listedIds(moved))")
}

/// The data source's identifiers, in list order.
func listedIds(_ feed: GoatThreadFeedView) -> [String] {
  (0..<feed.collectionView.numberOfItems(inSection: 0)).compactMap { item -> String? in
    (feed.collectionView.dataSource as? UICollectionViewDiffableDataSource<Int, ExactRowID>)?
      .itemIdentifier(for: IndexPath(item: item, section: 0))?.raw
  }
}

func visibleCellFor(_ feed: GoatThreadFeedView, _ id: String) -> FeedCell? {
  guard let position = feed.model.position(of: id) else { return nil }
  let indexPath = IndexPath(item: position, section: 0)
  // Estimated heights settle as cells are measured: scroll again until the row is on screen.
  for _ in 0..<5 {
    // Use the feed's jump so self-sizing cannot pull the pinned viewport back to the tail.
    feed.scrollToRow(id, position: "top", animated: false)
    feed.collectionView.layoutIfNeeded()
    if let cell = feed.collectionView.cellForItem(at: indexPath) as? FeedCell { return cell }
  }
  return nil
}

/// Prints the main-thread cost of one streaming append on a long message (model apply + list update +
/// layout). Reported, not asserted: wall-clock limits flake on loaded machines.
func measureStreaming() {
  let feed = makeFeed()
  let long = String(repeating: "A paragraph of earlier assistant output that already settled.\\n\\n", count: 300)
  feed.apply(batch(0, 1, #"{"op":"insert","afterId":null,"rows":[{"id":"a","kind":"assistant","text":{"base":0,"value":"\#(long)"}}]}"#))
  let initialLane = feed.model.row(id: "a")!.text!
  var offset = initialLane.base + initialLane.value.utf16.count
  var revision = 1
  var samples: [Double] = []
  for _ in 0..<200 {
    let chunk = "streamed tokens "
    let decoded = batch(revision, revision + 1, #"{"op":"appendText","id":"a","lane":"text","offset":\#(offset),"text":"\#(chunk)","base":0}"#)
    let start = DispatchTime.now().uptimeNanoseconds
    feed.apply(decoded)
    feed.collectionView.layoutIfNeeded()
    samples.append(Double(DispatchTime.now().uptimeNanoseconds - start) / 1_000_000)
    revision += 1
    offset += chunk.utf16.count
  }
  samples.sort()
  let p50 = samples[samples.count / 2]
  let p95 = samples[Int(Double(samples.count) * 0.95)]
  print(String(format: "streaming append on a %d-unit message: p50 %.3f ms, p95 %.3f ms (main thread, %d samples)",
               offset, p50, p95, samples.count))
}

