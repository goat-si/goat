import Foundation

var failures = 0
var checks = 0
func check(_ condition: Bool, _ message: @autoclosure () -> String) {
  checks += 1
  if !condition { failures += 1; print("FAIL: " + message()) }
}

func loadFixture(_ name: String) -> JSONValue {
  let dir = CommandLine.arguments[1]
  let data = FileManager.default.contents(atPath: dir + "/" + name)!
  return JSONValue.parse(data)!
}

func summarize(_ model: FeedModel) -> JSONValue {
  .array(model.rows.map { row in
    var object: [String: JSONValue] = ["id": .string(row.id), "kind": .string(row.kind.rawValue)]
    if let lane = row.text { object["text"] = .array([.number(Double(lane.base)), .string(lane.value)]) }
    if let lane = row.output { object["output"] = .array([.number(Double(lane.base)), .string(lane.value)]) }
    return .object(object)
  })
}

func diffJSON(_ diff: FeedDiff) -> JSONValue {
  let list: ([String]) -> JSONValue = { .array($0.map(JSONValue.string)) }
  return .object(["reset": .bool(diff.reset), "inserted": list(diff.inserted), "removed": list(diff.removed),
                  "reloaded": list(diff.reloaded), "updated": list(diff.updated), "text": list(diff.text)])
}

func testRowBatches() {
  // Dumb-view FeedModel commit tests (full row-batches.json conformance runs against Rust in FeedReducerConformanceSmoke.swift).
  var model = FeedModel()
  let row1 = FeedRow(id: "caf\u{00E9}", kind: .user, text: TextLane(base: 0, value: "NFC"), output: nil, fields: ["id": .string("caf\u{00E9}"), "kind": .string("user")])
  let row2 = FeedRow(id: "cafe\u{0301}", kind: .assistant, text: TextLane(base: 0, value: "NFD"), output: nil, fields: ["id": .string("cafe\u{0301}"), "kind": .string("assistant")])
  let resetDelta = FeedAppliedDelta(
    fromRevision: 0,
    revision: 1,
    diff: FeedDiff(reset: true),
    commands: FeedViewCommands(reset: true, structural: true, changesContentSize: true),
    resetRows: [row1, row2]
  )
  check(model.commit(resetDelta), "FeedModel commits reset delta")
  check(model.revision == 1 && model.rows.count == 2, "FeedModel holds NFC and NFD distinctly")
  check(model.row(id: "caf\u{00E9}")?.text?.value == "NFC", "ExactRowID NFC lookup")
  check(model.row(id: "cafe\u{0301}")?.text?.value == "NFD", "ExactRowID NFD lookup")
  let streamDelta = FeedAppliedDelta(
    fromRevision: 1,
    revision: 2,
    diff: FeedDiff(text: ["cafe\u{0301}:text"]),
    commands: FeedViewCommands(textUpdates: [FeedTextLaneUpdate(id: "cafe\u{0301}", lane: .text, position: 1)], changesContentSize: true),
    textDeltas: [.append(id: "cafe\u{0301}", lane: .text, position: 1, text: "!", base: 0)]
  )
  check(model.commit(streamDelta), "FeedModel commits streaming append delta")
  check(model.row(id: "cafe\u{0301}")?.text?.value == "NFD!", "FeedModel appended text")
  check(!model.commit(streamDelta), "FeedModel rejects stale fromRevision")
}

func testPolicies() {
  let fixture = loadFixture("policies.json")
  let html = fixture["htmlRenderNavigation"]!
  for item in html["cases"]!.array! {
    let url = item["url"]!.string!
    check(FeedNavigationPolicy.htmlRenderAllows(url: url, uri: html["uri"]!.string!) == item["allow"]!.bool!, "html nav " + url)
  }
  let mcp = fixture["mcpAppNavigation"]!
  let domains = mcp["frameDomains"]!.array!.map { $0.string! }
  for item in mcp["cases"]!.array! {
    let url = item["url"]!.string!
    let got = FeedNavigationPolicy.mcpAppAllows(url: url, isTopFrame: item["isTopFrame"]?.bool, appUri: mcp["appUri"]!.string!,
                                                frameDomains: domains, platform: item["platform"]!.string!)
    check(got == item["allow"]!.bool!, "mcp nav \(url) \(item["platform"]!.string!)")
  }
  for item in fixture["linkTargets"]!.array! {
    let href = item["href"]!.string!
    let got = FeedLinkTarget.classify(href, image: item["image"]!.bool!).json
    check(got == item["target"]!, "link \(href.debugDescription) -> \(got)")
  }
  var pool = WebViewLru()
  for step in fixture["webViewLru"]!["steps"]!.array! {
    var evicted: [String] = []
    switch step["op"]!.string! {
    case "touch":
      let result = pool.touch(step["id"]!.string!)
      check(result.granted == step["granted"]!.bool!, "lru granted \(step)")
      evicted = result.evicted
    case "pressure": evicted = pool.setPressure(WebViewPressure(rawValue: step["level"]!.string!)!)
    default: pool.remove(step["id"]!.string!)
    }
    check(pool.live == step["live"]!.array!.map { $0.string! }, "lru live \(pool.live) \(step)")
    check(evicted == step["evicted"]!.array!.map { $0.string! }, "lru evicted \(evicted) \(step)")
  }
  let anchorFixture = fixture["pinnedTailAnchor"]!
  var anchor = PinnedTailAnchor(threshold: anchorFixture["threshold"]!.number!)
  func emitJSON(_ event: ScrollPositionEvent?) -> JSONValue {
    event.map { .object(["pinned": .bool($0.pinned), "nearBottom": .bool($0.nearBottom)]) } ?? .null
  }
  func targetJSON(_ value: Double?) -> JSONValue { value.map { .number($0) } ?? .null }
  for step in anchorFixture["steps"]!.array! {
    let label = "anchor \(step)"
    switch step["op"]!.string! {
    case "content":
      check(targetJSON(anchor.contentChanged(contentHeight: step["contentHeight"]!.number!, viewport: step["viewport"]!.number!)) == step["target"]!, label)
    case "scroll":
      check(emitJSON(anchor.scrolled(offset: step["offset"]!.number!, contentHeight: step["contentHeight"]!.number!,
                                     viewport: step["viewport"]!.number!, user: step["user"]!.bool!)) == step["emit"]!, label)
    case "inset":
      let result = anchor.insetChanged(contentHeight: step["contentHeight"]!.number!, viewport: step["viewport"]!.number!)
      check(targetJSON(result.target) == step["target"]! && emitJSON(result.emit) == step["emit"]!, label)
    case "repin":
      let result = anchor.repin(contentHeight: step["contentHeight"]!.number!, viewport: step["viewport"]!.number!)
      check(targetJSON(result.target) == step["target"]! && emitJSON(result.emit) == step["emit"]!, label)
    case "unpin":
      check(emitJSON(anchor.unpin()) == step["emit"]!, label)
    default:
      anchor.liftMode = KeyboardLiftMode(rawValue: step["mode"]!.string!)!
    }
    check(anchor.pinned == step["pinned"]!.bool! && anchor.nearBottom == step["nearBottom"]!.bool!, label + " state")
  }
}

func blockJSON(_ block: MarkdownBlock) -> JSONValue {
  func runs(_ runs: [MarkdownRun]) -> JSONValue {
    .array(runs.map { run in
      var object: [String: JSONValue] = ["t": .string(run.kind.rawValue), "s": .string(run.text)]
      if run.bold { object["bold"] = .bool(true) }
      if run.italic { object["italic"] = .bool(true) }
      if run.strike { object["strike"] = .bool(true) }
      if let url = run.url { object["url"] = .string(url) }
      return .object(object)
    })
  }
  switch block {
  case .paragraph(let r): return .object(["t": .string("p"), "runs": runs(r)])
  case .heading(let level, let r): return .object(["t": .string("h"), "level": .number(Double(level)), "runs": runs(r)])
  case .code(let lang, let code, let open): return .object(["t": .string("code"), "lang": .string(lang), "code": .string(code), "open": .bool(open)])
  case .quote(let r): return .object(["t": .string("quote"), "runs": runs(r)])
  case .list(let ordered, let start, let items):
    return .object(["t": .string("list"), "ordered": .bool(ordered), "start": .number(Double(start)), "items": .array(items.map(runs))])
  case .rule: return .object(["t": .string("hr")])
  }
}

func testMarkdown() {
  var corpus = ""
  for item in loadFixture("markdown.json")["cases"]!.array! {
    let input = item["input"]!.string!
    let got = JSONValue.array(FeedMarkdown.parse(input).map(blockJSON))
    check(got == item["blocks"]!, "markdown " + item["name"]!.string! + ": \(got)")
    corpus += input + "\n\n"
  }
  // Streaming: the incremental cache equals a full parse at every prefix.
  var cache = MarkdownCache()
  var prefix = ""
  for character in corpus {
    prefix.append(character)
    let incremental = cache.update(prefix)
    if incremental != FeedMarkdown.parse(prefix) { check(false, "markdown cache diverged at \(prefix.count)"); return }
  }
  check(true, "markdown cache")
  let unmatched = String(repeating: "[ **가 ", count: 10_000)
  check(FeedMarkdown.inline(unmatched) == [MarkdownRun(kind: .text, text: unmatched)], "many unmatched openers")
}

extension FeedLinkTarget {
  /// The shared fixture's `{ kind, value }` shape.
  var json: JSONValue {
    switch self {
    case .web(let url): return .object(["kind": .string("web"), "value": .string(url)])
    case .file(let path): return .object(["kind": .string("file"), "value": .string(path)])
    case .media(let url): return .object(["kind": .string("media"), "value": .string(url)])
    case .thread(let id): return .object(["kind": .string("thread"), "value": .string(id)])
    case .goat(let url): return .object(["kind": .string("goat"), "value": .string(url)])
    case .blocked: return .object(["kind": .string("blocked"), "value": .null])
    }
  }
}
