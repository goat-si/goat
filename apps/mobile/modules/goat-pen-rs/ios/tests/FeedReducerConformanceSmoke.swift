import Foundation

/// Swift 6 conformance smoke test executing the real `GoatFeedReducerBridge` + `FeedModel` +
/// `FeedReducerRegistry` + `RowProjectorHandle` against the compiled Rust `goat2-client-ffi` library.
func feedReducerConformance() throws {
  // 1. Lazy registration: registering the named factory must work and expose availability without touching Rust.
  FeedReducerRegistry.shared.register(GoatFeedReducerBridge.make)
  expect(FeedReducerRegistry.shared.isAvailable, "FeedReducerRegistry should report available after registration")

  // Locate shared fixture relative to repository root (current working directory during generate-bindings.sh / check-host).
  let cwd = FileManager.default.currentDirectoryPath
  let candidatePaths = [
    cwd + "/apps/mobile/modules/goat-thread-feed/tests/fixtures/row-batches.json",
    cwd + "/modules/goat-thread-feed/tests/fixtures/row-batches.json",
  ]
  guard let fixturePath = candidatePaths.first(where: { FileManager.default.fileExists(atPath: $0) }),
        let fixtureData = FileManager.default.contents(atPath: fixturePath),
        let fixtureRaw = try JSONSerialization.jsonObject(with: fixtureData) as? [String: Any],
        let cases = fixtureRaw["cases"] as? [[String: Any]] else {
    expect(false, "could not load shared row-batches.json from \(candidatePaths)")
    return
  }

  func summarize(_ model: FeedModel) -> JSONValue {
    .array(model.rows.map { row in
      var obj: [String: JSONValue] = [
        "id": .string(row.id),
        "kind": .string(row.kind.rawValue),
      ]
      if let t = row.text { obj["text"] = .array([.number(Double(t.base)), .string(t.value)]) }
      if let o = row.output { obj["output"] = .array([.number(Double(o.base)), .string(o.value)]) }
      return .object(obj)
    })
  }

  func diffJSON(_ diff: FeedDiff) -> JSONValue {
    let arr: ([String]) -> JSONValue = { .array($0.map(JSONValue.string)) }
    return .object([
      "reset": .bool(diff.reset),
      "inserted": arr(diff.inserted),
      "removed": arr(diff.removed),
      "reloaded": arr(diff.reloaded),
      "updated": arr(diff.updated),
      "text": arr(diff.text),
    ])
  }

  // 2. Replay EVERY shared fixture case through BOTH structured dictionary (hot path) AND legacy JSON path.
  var totalSteps = 0
  for testCase in cases {
    let name = (testCase["name"] as? String) ?? "<unnamed>"
    guard let steps = testCase["steps"] as? [[String: Any]] else {
      expect(false, "\(name): missing steps")
      continue
    }
    guard let structuredBackend = FeedReducerRegistry.shared.makeBackend(),
          let jsonBackend = FeedReducerRegistry.shared.makeBackend() else {
      expect(false, "makeBackend returned nil")
      return
    }
    var structuredModel = FeedModel()
    var jsonModel = FeedModel()

    for (idx, step) in steps.enumerated() {
      totalSteps += 1
      let label = "\(name) step \(idx)"
      guard let batchObj = step["batch"],
            let expectRaw = step["expect"],
            let expected = JSONValue.from(expectRaw) else {
        expect(false, "\(label): malformed fixture step")
        continue
      }

      let batchJsonData = try JSONSerialization.data(withJSONObject: batchObj, options: [.fragmentsAllowed])
      let batchJson = String(decoding: batchJsonData, as: UTF8.self)
      let structuredDict = (batchObj as? [String: Any]) ?? [:]

      let beforeStructured = summarize(structuredModel)
      let beforeJson = summarize(jsonModel)
      let outStructured = try structuredBackend.applyBatchStructured(structuredDict)
      let outJson = try jsonBackend.applyBatchJson(batchJson)

      expect(outStructured == outJson, "\(label): structured and JSON outcomes diverged")

      if expected["accepted"]?.bool == true {
        guard case let .applied(delta) = outStructured else {
          expect(false, "\(label): expected applied, got \(outStructured)")
          continue
        }
        guard case let .applied(jsonDelta) = outJson else {
          expect(false, "\(label): json expected applied")
          continue
        }
        expect(structuredModel.commit(delta), "\(label): structured model commit failed")
        expect(jsonModel.commit(jsonDelta), "\(label): json model commit failed")
        expect(delta.revision == expected["revision"]?.count, "\(label): revision mismatch")
        expect(diffJSON(delta.diff) == expected["diff"], "\(label): diff mismatch \(delta.diff)")
        expect(summarize(structuredModel) == expected["rows"], "\(label): structured rows mismatch")
        expect(summarize(jsonModel) == expected["rows"], "\(label): json rows mismatch")
      } else {
        guard case let .rejected(rev, reason, opIndex) = outStructured else {
          expect(false, "\(label): expected rejected, got applied")
          continue
        }
        expect(rev == expected["revision"]?.count, "\(label): rejection revision mismatch")
        expect(reason.rawValue == expected["reason"]?.string, "\(label): rejection reason \(reason.rawValue) != \(String(describing: expected["reason"]?.string))")
        expect(opIndex == Int(expected["opIndex"]?.number ?? -999), "\(label): opIndex \(opIndex)")
        expect(summarize(structuredModel) == beforeStructured, "\(label): structured model mutated on rejection")
        expect(summarize(jsonModel) == beforeJson, "\(label): json model mutated on rejection")
      }
    }
  }
  expect(totalSteps >= 59, "expected >= 59 fixture steps, ran \(totalSteps)")

  // 3. ExactRowID: canonically equivalent Unicode strings ("caf\u{00E9}" vs "cafe\u{0301}") stay distinct.
  let nfc = ExactRowID("caf\u{00E9}")
  let nfd = ExactRowID("cafe\u{0301}")
  expect(nfc != nfd, "ExactRowID must distinguish NFC vs NFD")
  var lru = WebViewLru()
  _ = lru.touch(nfc.raw)
  _ = lru.touch(nfd.raw)
  expect(lru.live.count == 2, "WebViewLru must hold NFC and NFD separately")

  // 4. 3,000-row catch-up + 200 streaming appends verifying incremental TextLaneDelta.append & O(1) commit.
  let perfBackend = GoatFeedReducerBridge()
  var perfModel = FeedModel()
  var rows3k: [[String: Any]] = []
  rows3k.reserveCapacity(3_000)
  for i in 0..<3_000 {
    rows3k.append([
      "id": "r-\(i)",
      "kind": i % 2 == 0 ? "user" : "assistant",
      "text": ["base": 0, "value": "row \(i)"],
    ])
  }
  let catchup = try perfBackend.applyBatchStructured([
    "fromRevision": 0,
    "revision": 1,
    "hasMore": false,
    "ops": [["op": "resetWindow", "rows": rows3k]],
  ])
  guard case let .applied(catchupDelta) = catchup else {
    expect(false, "3,000-row catch-up must apply")
    return
  }
  expect(perfModel.commit(catchupDelta), "3,000-row catch-up model commit")
  expect(perfModel.rows.count == 3_000, "3,000 rows committed")

  var offset = "row 2999".utf16.count
  for step in 0..<200 {
    let piece = step % 5 == 0 ? " 🚀" : " tok"
    let out = try perfBackend.applyBatchStructured([
      "fromRevision": 1 + step,
      "revision": 2 + step,
      "hasMore": false,
      "ops": [[
        "op": "appendText",
        "id": "r-2999",
        "lane": "text",
        "offset": offset,
        "text": piece,
        "base": 0,
      ]],
    ])
    guard case let .applied(delta) = out else {
      expect(false, "stream step \(step) must apply")
      return
    }
    expect(!delta.commands.structural, "stream append must be non-structural")
    expect(delta.changedRows.isEmpty, "stream append must not resend full row")
    expect(delta.textDeltas.count == 1, "stream append emits 1 textDelta")
    expect(perfModel.commit(delta), "stream step \(step) commit")
    offset += piece.utf16.count
  }
  expect(perfModel.revision == 201, "expected revision 201 after 200 stream appends")

  // 5. RowProjectorHandle end-to-end drainIntoStore + divergence recovery.
  let scope = StreamScope.thread(key: ThreadKey(accountGeneration: 1, environmentId: "env", machineId: nil, threadId: "t-proj"))
  let indexes = CardIndexes(hostNodeId: nil)
  let store = FeedReducerHandle()
  let projector = RowProjectorHandle(scope: scope, options: FfiProjectorOptions(markdown: false, showUnlistedReplies: false))
  try projector.setEntries(
    entries: [.row(row: FfiEntryRow(
      key: "u1",
      body: .user(pending: false, timestamp: "12:00", meta: "ok", actions: nil),
      text: FfiTextLane(base: 0, value: "hello"),
      output: nil,
      live: nil,
      hideWhileBlank: false
    ))],
    indexes: indexes
  )
  let drained = try projector.drainIntoStore(store: store, byteBudget: 65_536)
  guard case let .applied(batch) = drained else {
    expect(false, "RowProjectorHandle.drainIntoStore must apply")
    return
  }
  let countAfterDrain = try store.rowCount()
  expect(batch.revision == 1 && countAfterDrain == 1, "projector drained 1 row into store")

  // Reset store -> next drain triggers RejectedAndReset and recovers on the following drain.
  try store.reset()
  try projector.setEntries(
    entries: [.row(row: FfiEntryRow(
      key: "u2",
      body: .status(tone: .info),
      text: FfiTextLane(base: 0, value: "recovered"),
      output: nil,
      live: nil,
      hideWhileBlank: false
    ))],
    indexes: indexes
  )
  let diverged = try projector.drainIntoStore(store: store, byteBudget: 65_536)
  guard case .rejectedAndReset(_, _, let rev) = diverged, rev == 0 else {
    expect(false, "expected rejectedAndReset at rev 0, got \(diverged)")
    return
  }
  let recovered = try projector.drainIntoStore(store: store, byteBudget: 65_536)
  guard case let .applied(recBatch) = recovered, recBatch.diff.reset else {
    expect(false, "expected reset recovery batch")
    return
  }
  expect((try store.rowCount()) == 1, "store recovered cleanly with 1 row")
  expect(feedIsHttpUrl(url: "https://goat.si/x"), "Rust feedIsHttpUrl accepts https")
  expect(!feedIsHttpUrl(url: "javascript:alert(1)"), "Rust feedIsHttpUrl rejects javascript")
  let limits = rowBatchLimits()
  expect(limits.maxOps == 65_536 && limits.maxRows == 65_536, "rowBatchLimits exported cleanly")
}
