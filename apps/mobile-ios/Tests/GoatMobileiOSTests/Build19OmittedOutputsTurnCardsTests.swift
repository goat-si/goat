import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class Build19OmittedOutputsTurnCardsTests: XCTestCase {
    // MARK: - P0-A1: outputOmitted, Summarized Input, Lazy Fetch & Cache

    func testP0A1_CommandExecutionOutputOmittedExpandsAndNeedsLazyFetch() throws {
        let pageJSON = #"""
        {
          "type": "page",
          "threadId": "thr-1",
          "lines": [
            {
              "seq": 1,
              "type": "item.completed",
              "runId": "run-1",
              "item": {
                "type": "command_execution",
                "id": "cmd-omitted",
                "input": "",
                "outputOmitted": true,
                "exitCode": 0
              }
            },
            {
              "seq": 2,
              "type": "item.completed",
              "runId": "run-1",
              "item": {
                "type": "command_execution",
                "id": "cmd-snake",
                "command": "git status",
                "output_omitted": true
              }
            }
          ]
        }
        """#
        let feed = try XCTUnwrap(projectFeed(pageJSON))
        let cmd1 = try XCTUnwrap(activity(in: feed, id: "cmd-omitted"))
        XCTAssertTrue(cmd1.outputOmitted)
        XCTAssertTrue(cmd1.canExpand, "outputOmitted command_execution must show chevron and expand even when inline input/output are empty")
        XCTAssertTrue(cmd1.needsLazyDetailFetch)

        let cmd2 = try XCTUnwrap(activity(in: feed, id: "cmd-snake"))
        XCTAssertTrue(cmd2.outputOmitted)
        XCTAssertEqual(cmd2.callText, "git status")
        XCTAssertTrue(cmd2.canExpand)
        XCTAssertTrue(cmd2.needsLazyDetailFetch)
    }

    func testP0A1_DynamicToolOutputOmittedAndSummarizedInputExpandAndNeedLazyFetch() throws {
        let pageJSON = #"""
        {
          "type": "page",
          "threadId": "thr-1",
          "lines": [
            {
              "seq": 1,
              "type": "item.completed",
              "runId": "run-1",
              "item": {
                "type": "dynamic_tool",
                "id": "dt-omitted",
                "toolName": "mcp__docs__fetch",
                "input": { "truncated": true, "summary": "3 files (12 KB)" },
                "outputOmitted": true,
                "toolSummary": "Fetched 3 docs"
              }
            },
            {
              "seq": 2,
              "type": "item.completed",
              "runId": "run-1",
              "item": {
                "type": "dynamic_tool",
                "id": "dt-input-only",
                "toolName": "mcp__repo__patch",
                "input": { "truncated": true, "summary": "Large diff payload" }
              }
            }
          ]
        }
        """#
        let feed = try XCTUnwrap(projectFeed(pageJSON))
        let dt1 = try XCTUnwrap(activity(in: feed, id: "dt-omitted"))
        XCTAssertTrue(dt1.outputOmitted)
        XCTAssertTrue(dt1.inputSummarized)
        XCTAssertEqual(dt1.callText, "3 files (12 KB)")
        XCTAssertEqual(dt1.detail, "Fetched 3 docs")
        XCTAssertTrue(dt1.canExpand)
        XCTAssertTrue(dt1.needsLazyDetailFetch)

        let dt2 = try XCTUnwrap(activity(in: feed, id: "dt-input-only"))
        XCTAssertFalse(dt2.outputOmitted)
        XCTAssertTrue(dt2.inputSummarized)
        XCTAssertTrue(dt2.canExpand)
        XCTAssertTrue(dt2.needsLazyDetailFetch)
    }

    func testP0A1_DetailParserExtractsFullInputOutputLinksAndSafeRasterImages() throws {
        // 1x1 PNG base64
        let pngBase64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8/5+hHgAHggJ/PchI7wAAAABJRU5ErkJggg=="
        let rawJSON = """
        {
          "turnItem": {
            "id": "dt-1",
            "type": "dynamic_tool",
            "body": {
              "type": "dynamic_tool",
              "toolName": "mcp__docs__inspect",
              "input": { "path": "Sources/App.swift", "limit": 50 },
              "output": {
                "content": [
                  { "type": "text", "text": "Inspection complete." },
                  { "type": "image", "mimeType": "image/png", "data": "\(pngBase64)" },
                  { "type": "image", "mimeType": "image/svg+xml", "data": "PHN2Zz48L3N2Zz4=" },
                  { "type": "resource_link", "uri": "https://example.com/report", "title": "Full Report" },
                  { "type": "resource", "resource": { "uri": "file:///tmp/trace.log", "name": "Trace Log" } }
                ]
              }
            }
          }
        }
        """
        let activity = ThreadFeedActivity(
            id: "dt-1", createdAt: Date(), runID: "run-9",
            kind: .dynamicTool, lifecycle: .completed, action: .other,
            label: "Inspect", outputOmitted: true, inputSummarized: true
        )
        let parsed = try XCTUnwrap(ThreadWorkItemDetailParser.parse(rawJSON: rawJSON, activity: activity))
        XCTAssertEqual(parsed.callText, "limit 50\npath Sources/App.swift")
        XCTAssertEqual(parsed.outputText, "Inspection complete.")
        XCTAssertEqual(parsed.images.count, 1, "Raster PNG must parse while SVG must be rejected")
        XCTAssertEqual(parsed.links, [
            ThreadWorkItemOutputLink(uri: "https://example.com/report", name: "Full Report"),
            ThreadWorkItemOutputLink(uri: "file:///tmp/trace.log", name: "Trace Log"),
        ])

        // Non-object JSON literals must return nil instead of fake text.
        XCTAssertNil(ThreadWorkItemDetailParser.parse(rawJSON: "null", activity: activity))
        XCTAssertNil(ThreadWorkItemDetailParser.parse(rawJSON: "[]", activity: activity))
        XCTAssertNil(ThreadWorkItemDetailParser.parse(rawJSON: "true", activity: activity))
    }

    @MainActor
    func testP0A1_InMemoryCacheDeduplicatesHitsRetriesAndEvictsLRU() async {
        let cache = ThreadWorkItemDetailCache(maxEntries: 2)
        let act1 = ThreadFeedActivity(
            id: "cmd-1", createdAt: Date(), runID: "run-1",
            kind: .commandExecution, lifecycle: .completed, action: .command,
            label: "Run", outputOmitted: true
        )
        let counter = LockedCounter()
        let key1 = ThreadWorkItemDetailCache.cacheKey(threadID: "hub::thr-1", itemID: "cmd-1", runID: "run-1")

        let first = await cache.load(key: key1, activity: act1) { itemID, runID in
            XCTAssertEqual(itemID, "cmd-1")
            XCTAssertEqual(runID, "run-1")
            counter.increment()
            return #"{"turnItem":{"body":{"type":"command_execution","input":"echo hi","output":"hi\n","exitCode":0}}}"#
        }
        if case .loaded(let detail) = first {
            XCTAssertEqual(detail.outputText, "hi")
            XCTAssertEqual(detail.callText, "echo hi")
        } else {
            XCTFail("Expected loaded state, got \(first)")
        }

        // Second load hits memory cache without re-fetching.
        _ = await cache.load(key: key1, activity: act1) { _, _ in
            counter.increment()
            return "{}"
        }
        XCTAssertEqual(counter.value, 1)

        // Failed fetch can be retried and recovers.
        let keyFail = ThreadWorkItemDetailCache.cacheKey(threadID: "hub::thr-1", itemID: "cmd-fail", runID: "run-1")
        let actFail = ThreadFeedActivity(id: "cmd-fail", createdAt: Date(), runID: "run-1", kind: .commandExecution, lifecycle: .completed, outputOmitted: true)
        let failed = await cache.load(key: keyFail, activity: actFail) { _, _ in
            throw GoatCoreError.rpcFailure(message: "temporary timeout")
        }
        if case .failed(let msg) = failed {
            XCTAssertTrue(msg.contains("temporary timeout"))
        } else {
            XCTFail("Expected failed state, got \(failed)")
        }
        let retried = await cache.load(key: keyFail, activity: actFail, forceRetry: true) { _, _ in
            #"{"turnItem":{"body":{"output":"recovered output"}}}"#
        }
        if case .loaded(let detail) = retried {
            XCTAssertEqual(detail.outputText, "recovered output")
        } else {
            XCTFail("Expected loaded state after retry, got \(retried)")
        }

        // Third entry evicts LRU entry (`key1`) when maxEntries == 2.
        let key3 = ThreadWorkItemDetailCache.cacheKey(threadID: "hub::thr-1", itemID: "cmd-3", runID: "run-1")
        let act3 = ThreadFeedActivity(id: "cmd-3", createdAt: Date(), runID: "run-1", kind: .commandExecution, lifecycle: .completed, outputOmitted: true)
        _ = await cache.load(key: key3, activity: act3) { _, _ in #"{"turnItem":{"body":{"output":"third"}}}"# }
        XCTAssertNil(cache.state(forKey: key1))
        XCTAssertNotNil(cache.state(forKey: keyFail))
        XCTAssertNotNil(cache.state(forKey: key3))
    }

    func testP0A1_LiveGetTurnItemPassesRunIDAndRemoteMachinePreservingRawJSON() async throws {
        let bridge = FakeNativeClientBridge()
        let hubEnv = "11111111-2222-3333-4444-555555555519"
        let hubNode = "hubnode26charbase32ident19"
        let peerNode = "peernode26charbase32id19"
        let peerName = "Mac Studio"
        let remoteThread = "thr-remote-19"

        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.b19.omitted.\(UUID().uuidString)"
        )
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: hubEnv,
                nodeID: hubNode,
                displayName: "Hub Mac",
                remoteNoisePubB64: "bm9pc2VwdWI=",
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "hub.local",
                routeKindRaw: "penRelay"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            botSettingsHostStatusWaitTimeoutNanoseconds: 200_000_000,
            enableNetworkMonitor: false
        )
        client.lock.withLock {
            client.socketIDByEnv[hubEnv] = "sock-hub-19"
            client.connectionStatusByEnv[hubEnv] = .online
        }

        bridge.emitInboundFrame(
            environmentID: hubEnv,
            socketID: "sock-hub-19",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "fleet",
                "machines": [[
                    "penNodeId": peerNode,
                    "status": [
                        "machine": ["nodeId": peerNode, "name": peerName],
                        "state": "online",
                        "enabled": true,
                        "hidden": false,
                        "link": ["direct": false],
                    ],
                ]],
            ])
        )
        let rawEnvelope = #"{"turnItem":{"id":"item-omitted","body":{"type":"dynamic_tool","output":{"content":[{"type":"text","text":"Full log"},{"type":"resource_link","uri":"https://goat.si/doc","title":"Doc"}]}}}}"#
        bridge.rpcResponder = { method, _ in
            XCTAssertEqual(method, "get_turn_item")
            return (true, rawEnvelope, nil)
        }

        let scopedRemote = HostScopedThreadID.format(environmentID: hubEnv, threadID: "goat2-remote:\(peerNode):\(remoteThread)")
        let raw = try await client.loadTurnItemRawJSON(threadID: scopedRemote, itemID: "item-omitted", runID: "run-77")
        XCTAssertEqual(raw, rawEnvelope)

        let rpc = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "get_turn_item" }))
        XCTAssertEqual(rpc.environmentID, hubEnv)
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(rpc.paramsJSON))
        XCTAssertEqual(params["threadId"] as? String, remoteThread)
        XCTAssertEqual(params["itemId"] as? String, "item-omitted")
        XCTAssertEqual(params["runId"] as? String, "run-77")
        XCTAssertEqual((params["machine"] as? [String: Any])?["nodeId"] as? String, peerNode)
    }

    // MARK: - P0-A4: web_search & file_search item["results"]

    func testP0A4_FileSearchResultsGroupByFileAndExpandWithoutPattern() throws {
        let pageJSON = #"""
        {
          "type": "page",
          "threadId": "thr-1",
          "lines": [
            {
              "seq": 1,
              "type": "item.completed",
              "runId": "run-1",
              "item": {
                "type": "file_search",
                "id": "fs-matches",
                "results": [
                  { "fileName": "Sources/A.swift", "line": 12, "column": 5, "preview": "let value = 42  " },
                  { "fileName": "Sources/A.swift", "line": 20, "preview": "return value" },
                  { "fileName": "Sources/B.swift", "line": 3, "preview": "import Foundation" }
                ]
              }
            },
            {
              "seq": 2,
              "type": "item.completed",
              "runId": "run-1",
              "item": {
                "type": "file_search",
                "id": "fs-plain",
                "pattern": "*.swift",
                "results": [
                  { "fileName": "Sources/A.swift" },
                  { "fileName": "Sources/B.swift" }
                ]
              }
            }
          ]
        }
        """#
        let feed = try XCTUnwrap(projectFeed(pageJSON))
        let matches = try XCTUnwrap(activity(in: feed, id: "fs-matches"))
        XCTAssertEqual(matches.searchResults.count, 3)
        XCTAssertTrue(matches.canExpand)
        XCTAssertEqual(
            matches.detail,
            """
            Sources/A.swift
            12:5: let value = 42
            20: return value

            Sources/B.swift
            3: import Foundation
            """
        )

        let plain = try XCTUnwrap(activity(in: feed, id: "fs-plain"))
        XCTAssertEqual(plain.detail, "Sources/A.swift\nSources/B.swift")
    }

    func testP0A4_WebSearchResultsFormatMatchingRNItemDetail() throws {
        let pageJSON = #"""
        {
          "type": "page",
          "threadId": "thr-1",
          "lines": [
            {
              "seq": 1,
              "type": "item.completed",
              "runId": "run-1",
              "item": {
                "type": "web_search",
                "id": "ws-1",
                "results": [
                  { "title": "Swift Concurrency", "url": "https://swift.org/concurrency", "snippet": "Structured concurrency guide." },
                  { "url": "https://example.com/only-url", "snippet": "Fallback without title." }
                ]
              }
            }
          ]
        }
        """#
        let feed = try XCTUnwrap(projectFeed(pageJSON))
        let ws = try XCTUnwrap(activity(in: feed, id: "ws-1"))
        XCTAssertEqual(ws.searchResults.count, 2)
        XCTAssertTrue(ws.canExpand)
        XCTAssertEqual(
            ws.detail,
            """
            Swift Concurrency
            https://swift.org/concurrency
            Structured concurrency guide.

            https://example.com/only-url
            Fallback without title.
            """
        )
    }

    // MARK: - P1-A1: ScreenCell Screenshots, Receipts, Errors, Inline Summary & Lazy Fallback

    func testP1A1_ScreenCellParsesScreenshotsReceiptsErrorsAndInlineSummary() throws {
        let pageJSON = #"""
        {
          "type": "page",
          "threadId": "thr-1",
          "lines": [
            {
              "seq": 1,
              "type": "item.completed",
              "runId": "run-1",
              "item": {
                "type": "screen_cell",
                "id": "sc-1",
                "cellStatus": "deadline",
                "action": "observe",
                "engine": "chrome",
                "engineChoice": { "device": "mac-1", "engine": "chrome", "reason": "Signed-in profile active", "attempts": [] },
                "durationMs": 2400,
                "images": [
                  { "attachmentId": "att-1", "mimeType": "image/png", "width": 1280, "height": 800, "byteLen": 12000 },
                  { "attachmentId": "att-2", "mimeType": "image/jpeg", "width": 1280, "height": 800, "byteLen": 9000 },
                  { "attachmentId": "bad/id/../escape", "mimeType": "image/png", "width": 100, "height": 100, "byteLen": 100 },
                  { "attachmentId": "att-3", "mimeType": "image/png", "width": 100, "height": 100, "byteLen": 100 },
                  { "attachmentId": "att-4", "mimeType": "image/png", "width": 100, "height": 100, "byteLen": 100 },
                  { "attachmentId": "att-5-over-cap", "mimeType": "image/png", "width": 100, "height": 100, "byteLen": 100 }
                ],
                "receipts": [
                  { "action": "navigate", "target": "github.com", "verdict": "confirmed", "summary": "Loaded PR page" }
                ]
              }
            },
            {
              "seq": 2,
              "type": "item.completed",
              "runId": "run-1",
              "item": {
                "type": "dynamic_tool",
                "id": "sc-cua",
                "toolName": "mcp__goat__goat_screen_run",
                "status": "completed",
                "input": { "action": "click", "url": "https://docs.goat.si/guide" },
                "output": {
                  "screenRun": {
                    "status": "completed",
                    "durationMs": 1500,
                    "actionCount": 2,
                    "targets": [{ "kind": "tab", "label": "docs.goat.si" }],
                    "calls": [
                      { "method": "open_tab", "verdict": "confirmed" },
                      { "method": "click", "verdict": "confirmed" }
                    ]
                  },
                  "images": [{ "attachmentId": "cua-img-1", "mimeType": "image/png", "width": 800, "height": 600 }]
                }
              }
            }
          ]
        }
        """#
        let feed = try XCTUnwrap(projectFeed(pageJSON))
        let sc1 = try XCTUnwrap(activity(in: feed, id: "sc-1"))
        let scData1 = try XCTUnwrap(sc1.screenCell)
        XCTAssertEqual(scData1.images.map(\.attachmentID), ["att-1", "att-2", "att-3", "att-4"])
        XCTAssertEqual(scData1.receipts.count, 1)
        XCTAssertEqual(scData1.receipts.first?.action, "navigate")
        XCTAssertEqual(scData1.diagnosticNote, "Step timed out before finishing.")
        XCTAssertEqual(scData1.engineLabel, "Chrome")
        XCTAssertEqual(scData1.engineReason, "Signed-in profile active")
        XCTAssertEqual(scData1.inlinePrimary, "Chrome · Observed")
        XCTAssertEqual(scData1.inlineMeta, "2.4s · Failed")
        XCTAssertTrue(sc1.canExpand)

        let cua = try XCTUnwrap(activity(in: feed, id: "sc-cua"))
        let cuaData = try XCTUnwrap(cua.screenCell)
        XCTAssertEqual(cuaData.inlinePrimary, "docs.goat.si · Clicked")
        XCTAssertEqual(cuaData.inlineMeta, "2 actions · 1.5s")
        XCTAssertEqual(cuaData.images.map(\.attachmentID), ["cua-img-1"])
        XCTAssertEqual(cuaData.receipts.count, 2)

        // Lazy get_turn_item fallback merges freshly fetched screenshots & receipts onto a sparse screen_cell.
        let sparse = ThreadFeedActivity(
            id: "sc-sparse", createdAt: Date(), runID: "run-1",
            kind: .dynamicTool, lifecycle: .completed, action: .browser,
            label: "Browser · Observed", outputOmitted: true,
            screenCell: ThreadScreenCellData(title: "Inspect page", targetLabel: "Browser", targetKind: .browser, activityLabel: "Observed", action: "observe", status: .completed)
        )
        let lazyPayload = #"{"turnItem":{"body":{"type":"screen_cell","cellStatus":"failed","error":"Focus lost during click","action":"click","engine":"chrome","images":[{"attachmentId":"lazy-att-1","mimeType":"image/png","width":640,"height":480}],"receipts":[{"action":"click","target":"Submit","verdict":"refused"}]}}}"#
        let fetched = try XCTUnwrap(ThreadWorkItemDetailParser.parse(rawJSON: lazyPayload, activity: sparse))
        let merged = try XCTUnwrap(fetched.screenCell)
        XCTAssertEqual(merged.images.map(\.attachmentID), ["lazy-att-1"])
        XCTAssertEqual(merged.receipts.first?.status, "refused")
        XCTAssertEqual(merged.diagnosticNote, "Focus lost during click")
        XCTAssertEqual(fetched.images.map(\.id), ["lazy-att-1"])
    }

    // MARK: - P1-B1: thread_created targetMachine["nodeId"] & TurnThreadCards

    func testP1B1_ThreadCreatedParsesTargetMachineNodeIDAndTurnThreadCardsRouteRemote() throws {
        let pageJSON = #"""
        {
          "type": "page",
          "threadId": "thr-parent",
          "lines": [
            {
              "seq": 1,
              "type": "item.completed",
              "runId": "run-5",
              "item": {
                "type": "thread_created",
                "id": "tc-remote",
                "title": "iOS Build 19 Lane",
                "targetThreadId": "child-42",
                "targetModel": "gemini-neon",
                "targetMachine": { "nodeId": "peer-studio-7", "name": "Mac Studio" }
              }
            },
            {
              "seq": 2,
              "type": "item.completed",
              "runId": "run-5",
              "item": {
                "type": "dynamic_tool",
                "id": "dt-send-same",
                "toolName": "mcp__goat__goat_thread_send",
                "status": "completed",
                "input": { "threadId": "child-42", "text": "status?" },
                "output": { "status": "ok", "value": { "threadId": "child-42", "peerNodeId": "peer-studio-7", "host": "Mac Studio" } }
              }
            },
            {
              "seq": 3,
              "type": "item.completed",
              "runId": "run-5",
              "item": {
                "type": "dynamic_tool",
                "id": "dt-launch-omitted",
                "toolName": "mcp__goat__goat_call",
                "status": "completed",
                "input": { "path": "thread.launch", "args": { "title": "Android Parity" } },
                "outputOmitted": true,
                "outputMeta": { "threadId": "child-99" }
              }
            }
          ]
        }
        """#
        let feed = try XCTUnwrap(projectFeed(pageJSON))
        let tc = try XCTUnwrap(activity(in: feed, id: "tc-remote"))
        XCTAssertEqual(tc.notifiedChildThreadID, "child-42", "Keep raw thread ID for backward compatibility")
        XCTAssertEqual(tc.targetMachineNodeID, "peer-studio-7")
        XCTAssertEqual(tc.targetMachineName, "Mac Studio")

        let cards = TurnThreadCardsProjector.targets(in: feed.entries, forRunID: "run-5")
        XCTAssertEqual(cards.count, 2, "Send to same thread on same machine must deduplicate into the launch card")

        let first = cards[0]
        XCTAssertEqual(first.threadID, "child-42")
        XCTAssertEqual(first.title, "iOS Build 19 Lane")
        XCTAssertEqual(first.via, .launch)
        XCTAssertEqual(first.machineNodeID, "peer-studio-7")
        XCTAssertEqual(first.machineName, "Mac Studio")
        XCTAssertEqual(
            TurnThreadCardsProjector.destinationThreadID(for: first, currentThreadID: "hub::thr-parent", currentEnvironmentID: "hub"),
            "goat2-remote:peer-studio-7:child-42"
        )
        // Same-machine target opens directly without redundant goat2-remote prefix.
        XCTAssertEqual(
            TurnThreadCardsProjector.destinationThreadID(for: first, currentThreadID: "peer-studio-7::thr-parent", currentEnvironmentID: "peer-studio-7"),
            "child-42"
        )

        // Omitted launch target resolves its peerNodeId & host lazily from get_turn_item JSON.
        let second = cards[1]
        XCTAssertEqual(second.threadID, "child-99")
        XCTAssertEqual(second.title, "Android Parity")
        XCTAssertEqual(second.pendingSourceItemID, "dt-launch-omitted")
        let keptJSON = #"{"turnItem":{"body":{"type":"dynamic_tool","output":{"status":"ok","value":{"threadId":"child-99","peerNodeId":"peer-linux-2","host":"pen-cc"}}}}}"#
        let place = try XCTUnwrap(TurnThreadCardsExtractor.keptResultPlace(
            threadID: second.threadID, keptOutputRaw: XCTUnwrap(TurnThreadCardsExtractor.keptOutput(ofTurnItem: keptJSON))
        ))
        XCTAssertEqual(place.nodeID, "peer-linux-2")
        XCTAssertEqual(place.hostLabel, "pen-cc")
        let resolved = ThreadFeedTurnThreadTarget(threadID: second.threadID, machineNodeID: place.nodeID, machineName: place.hostLabel, placed: true)
        XCTAssertEqual(
            TurnThreadCardsProjector.destinationThreadID(for: resolved, currentThreadID: "hub::thr-parent", currentEnvironmentID: "hub"),
            "goat2-remote:peer-linux-2:child-99"
        )

        // Unplaced child launched from inside a relayed parent thread inherits the parent's remote context node.
        let inherited = ThreadFeedTurnThreadTarget(threadID: "child-relayed", via: .launch)
        XCTAssertEqual(
            TurnThreadCardsProjector.destinationThreadID(
                for: inherited,
                currentThreadID: "hub::goat2-remote:peer-context:thr-parent",
                currentEnvironmentID: "hub"
            ),
            "goat2-remote:peer-context:child-relayed"
        )
    }

    // MARK: - C-Gate R1 Regressions (P0-1, P0-2, P0-3, P1-1)

    func testCGateR1_P01_PlainGoatScreenRunCodeCallIsNotMisclassifiedAsScreenCell() throws {
        let pageJSON = #"""
        {
          "type": "page",
          "threadId": "thr-1",
          "lines": [
            {
              "seq": 1,
              "type": "item.completed",
              "runId": "run-1",
              "item": {
                "type": "dynamic_tool",
                "id": "dt-screen-code",
                "toolName": "goat_screen_run",
                "input": { "code": "phone.open()" },
                "output": "screenshot failed",
                "exitCode": 2
              }
            }
          ]
        }
        """#
        let feed = try XCTUnwrap(projectFeed(pageJSON))
        let act = try XCTUnwrap(activity(in: feed, id: "dt-screen-code"))
        XCTAssertNil(act.screenCell, "Plain JS-code goat_screen_run without structured screen-cell fields must stay a normal dynamic_tool")
        XCTAssertEqual(act.action, .other)
        XCTAssertEqual(act.detail, "screenshot failed")
        XCTAssertEqual(act.exitCode, 2)
    }

    func testCGateR1_P02_DetailParserPreservesZeroOneIntegersBooleansAndEmptyStrings() throws {
        let rawJSON = #"""
        {
          "turnItem": {
            "body": {
              "type": "dynamic_tool",
              "input": {
                "offset": 0,
                "limit": 1,
                "dryRun": false,
                "verbose": true,
                "prefix": ""
              },
              "output": 0
            }
          }
        }
        """#
        let activity = ThreadFeedActivity(
            id: "dt-nums", createdAt: Date(), runID: "run-1",
            kind: .dynamicTool, lifecycle: .completed, outputOmitted: true
        )
        let parsed = try XCTUnwrap(ThreadWorkItemDetailParser.parse(rawJSON: rawJSON, activity: activity))
        XCTAssertEqual(parsed.callText, "dryRun false\nlimit 1\noffset 0\nprefix \"\"\nverbose true")
        XCTAssertEqual(parsed.outputText, "0")
    }

    func testCGateR1_P03_ScreenCellSanitizerBlocksSecretsMetacopyTruncatedJSONStackFramesAndUnsafeURLs() {
        XCTAssertTrue(ThreadScreenCellSanitizer.hasSecretValue("sk-proj1234567890"))
        XCTAssertTrue(ThreadScreenCellSanitizer.hasSecretValue("ghp_1234567890abcdef"))
        XCTAssertTrue(ThreadScreenCellSanitizer.hasSecretValue("xoxb-123456789012"))
        XCTAssertTrue(ThreadScreenCellSanitizer.hasSecretValue("AKIAIOSFODNN7EXAMPLE"))
        XCTAssertTrue(ThreadScreenCellSanitizer.hasSecretValue("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0"))
        XCTAssertTrue(ThreadScreenCellSanitizer.hasSecretValue("passwd = mysecret"))
        XCTAssertTrue(ThreadScreenCellSanitizer.hasSecretValue("api-key : abc123"))
        XCTAssertTrue(ThreadScreenCellSanitizer.hasSecretValue("typed_text=hunter2"))

        XCTAssertNil(ThreadScreenCellSanitizer.sanitizeText("tool_call failed", maxLen: 120))
        XCTAssertNil(ThreadScreenCellSanitizer.sanitizeText("{\"error\":\"truncated without closing brace", maxLen: 120))
        XCTAssertEqual(
            ThreadScreenCellSanitizer.sanitizeText("Element detached at clickButton (page.js:42:9)", maxLen: 120, stripStackFrame: true),
            "Element detached"
        )

        XCTAssertNil(ThreadScreenCellSanitizer.extractSafeHostname("file:///etc/passwd"))
        XCTAssertNil(ThreadScreenCellSanitizer.extractSafeHostname("https://user:pass@example.com/path"))
        XCTAssertEqual(ThreadScreenCellSanitizer.extractSafeHostname("https://docs.goat.si/guide"), "docs.goat.si")
    }

    func testCGateR1_P11_TurnThreadCardsSupportAliasesOmittedBatchesAndLocalLaunchHostGuard() throws {
        let pageJSON = #"""
        {
          "type": "page",
          "threadId": "thr-1",
          "lines": [
            {
              "seq": 1,
              "type": "item.completed",
              "runId": "run-alias",
              "item": {
                "type": "dynamic_tool",
                "id": "dt-batch",
                "toolName": "t3-code:create_threads",
                "status": "completed",
                "input": {},
                "outputOmitted": true,
                "outputMeta": {
                  "threads": [
                    { "threadId": "batch-1" },
                    { "threadId": "batch-2" }
                  ]
                }
              }
            },
            {
              "seq": 2,
              "type": "item.completed",
              "runId": "run-alias",
              "item": {
                "type": "dynamic_tool",
                "id": "dt-local-launch",
                "toolName": "goat-direct_goat_call",
                "status": "completed",
                "input": { "tool": "thread.launch", "args": { "title": "Local Helper" } },
                "outputOmitted": true,
                "outputMeta": { "threadId": "local-child-1" }
              }
            }
          ]
        }
        """#
        let feed = try XCTUnwrap(projectFeed(pageJSON))
        let targets = TurnThreadCardsProjector.targets(in: feed.entries, forRunID: "run-alias")
        XCTAssertEqual(targets.map(\.threadID), ["batch-1", "batch-2", "local-child-1"])

        // Local launch result naming this machine in `host` without `peerNodeId` must NOT set machineName.
        let localTarget = try XCTUnwrap(targets.first(where: { $0.threadID == "local-child-1" }))
        let localKept = #"{"turnItem":{"body":{"type":"dynamic_tool","output":{"status":"ok","value":{"threadId":"local-child-1","host":"juns-macbook-pro"}}}}}"#
        let localPlace = try XCTUnwrap(TurnThreadCardsExtractor.keptResultPlace(
            threadID: localTarget.threadID, keptOutputRaw: XCTUnwrap(TurnThreadCardsExtractor.keptOutput(ofTurnItem: localKept))
        ))
        XCTAssertNil(localPlace.nodeID)
        XCTAssertNil(localPlace.hostLabel, "Local launch without peerNodeId must not label this machine as a remote host")

        // Kept payload that still has outputOmitted: true must fail closed (nil).
        let stillOmitted = #"{"turnItem":{"body":{"type":"dynamic_tool","outputOmitted":true,"output":{"threadId":"local-child-1"}}}}"#
        XCTAssertNil(TurnThreadCardsExtractor.keptOutput(ofTurnItem: stillOmitted))
    }

    // MARK: - C-Gate R2 Regressions (P1-1..P1-6 + P2s)

    func testCGateR2_P11_RunPrefixGoatCallAndArgumentsArgsUnwrap() throws {
        let pageJSON = #"""
        {
          "type": "page",
          "threadId": "thr-1",
          "lines": [
            {
              "seq": 1,
              "type": "item.completed",
              "runId": "run-r2",
              "item": {
                "type": "dynamic_tool",
                "id": "dt-run-goat-call",
                "toolName": "Run mcp_goat_goat_call",
                "status": "completed",
                "input": { "arguments": { "path": "thread.launch", "args": { "title": "Wrapped Title" } } },
                "output": { "status": "ok", "value": { "threadId": "thr-wrapped-1", "peerNodeId": "peer-r2", "host": "Build Mini" } }
              }
            }
          ]
        }
        """#
        let feed = try XCTUnwrap(projectFeed(pageJSON))
        let targets = TurnThreadCardsProjector.targets(in: feed.entries, forRunID: "run-r2")
        XCTAssertEqual(targets.count, 1)
        XCTAssertEqual(targets[0].threadID, "thr-wrapped-1")
        XCTAssertEqual(targets[0].title, "Wrapped Title")
        XCTAssertEqual(targets[0].machineNodeID, "peer-r2")
        XCTAssertEqual(targets[0].machineName, "Build Mini")
    }

    func testCGateR2_P12_HostOnlySendAndLocalNodeIDRouting() {
        let hostOnlySend = ThreadFeedTurnThreadTarget(
            threadID: "child-host-1", via: .send, machineNodeID: nil, machineName: "Mac Studio", placed: true
        )
        XCTAssertEqual(
            TurnThreadCardsProjector.destinationThreadID(
                for: hostOnlySend, currentThreadID: "hub-uuid::thr-p", currentEnvironmentID: "hub-uuid",
                currentMachineNodeID: "hub-pen-node", currentMachineName: "Hub MBP"
            ),
            HostScopedThreadID.format(environmentID: "Mac Studio", threadID: "child-host-1")
        )
        // Same local machine matched via currentMachineNodeID (even when currentEnvironmentID is an env UUID) must NOT wrap in goat2-remote:.
        let localByNode = ThreadFeedTurnThreadTarget(
            threadID: "child-local-1", via: .launch, machineNodeID: "hub-pen-node", machineName: "Hub MBP", placed: true
        )
        XCTAssertEqual(
            TurnThreadCardsProjector.destinationThreadID(
                for: localByNode, currentThreadID: "hub-uuid::thr-p", currentEnvironmentID: "hub-uuid",
                currentMachineNodeID: "hub-pen-node", currentMachineName: "Hub MBP"
            ),
            "child-local-1"
        )
    }

    func testCGateR2_P13_ScreenshotlessHealthyScreenCellDoesNotForceExpandOrSpuriousFetch() throws {
        let pageJSON = #"""
        {
          "type": "page",
          "threadId": "thr-1",
          "lines": [
            {
              "seq": 1,
              "type": "item.completed",
              "runId": "run-sc",
              "item": {
                "type": "screen_cell",
                "id": "sc-healthy-empty",
                "cellStatus": "completed",
                "action": "observe",
                "engine": "chrome",
                "durationMs": 125000,
                "images": []
              }
            }
          ]
        }
        """#
        let feed = try XCTUnwrap(projectFeed(pageJSON))
        let sc = try XCTUnwrap(activity(in: feed, id: "sc-healthy-empty"))
        XCTAssertNil(sc.detail)
        XCTAssertFalse(sc.canExpand)
        XCTAssertFalse(sc.needsLazyDetailFetch)
        XCTAssertEqual(sc.screenCell?.inlineMeta, "2m 5s", "Multi-unit duration must retain space between minutes and seconds")
        XCTAssertEqual(
            ThreadScreenCellSanitizer.sanitizeText("Crash at C:\\app\\run.js:12", maxLen: 120, stripStackFrame: true),
            "Crash"
        )
    }

    @MainActor
    func testCGateR2_P15_CacheTrueLRUPromotionLifecycleRevisionAndXCTestIsolation() async {
        XCTAssertNil(ThreadWorkItemDetailCache.defaultForCurrentProcess, "XCTest must isolate shared cache by default")
        let liveKey = ThreadWorkItemDetailCache.cacheKey(threadID: "t", itemID: "i", runID: "r", lifecycle: .inProgress)
        let doneKey = ThreadWorkItemDetailCache.cacheKey(threadID: "t", itemID: "i", runID: "r", lifecycle: .completed)
        XCTAssertNotEqual(liveKey, doneKey)

        let cache = ThreadWorkItemDetailCache(maxEntries: 2)
        let act1 = ThreadFeedActivity(id: "c1", createdAt: Date(), runID: "r", kind: .commandExecution, lifecycle: .completed, outputOmitted: true)
        let act2 = ThreadFeedActivity(id: "c2", createdAt: Date(), runID: "r", kind: .commandExecution, lifecycle: .completed, outputOmitted: true)
        let act3 = ThreadFeedActivity(id: "c3", createdAt: Date(), runID: "r", kind: .commandExecution, lifecycle: .completed, outputOmitted: true)
        _ = await cache.load(key: "k1", activity: act1) { _, _ in #"{"turnItem":{"body":{"output":"1"}}}"# }
        _ = await cache.load(key: "k2", activity: act2) { _, _ in #"{"turnItem":{"body":{"output":"2"}}}"# }
        // Access k1 again so k1 is promoted to MRU and k2 becomes LRU.
        _ = await cache.load(key: "k1", activity: act1) { _, _ in "{}" }
        _ = await cache.load(key: "k3", activity: act3) { _, _ in #"{"turnItem":{"body":{"output":"3"}}}"# }
        XCTAssertNotNil(cache.state(forKey: "k1"), "LRU hit on k1 must promote it ahead of k2")
        XCTAssertNil(cache.state(forKey: "k2"), "k2 should be evicted as least-recently-used")
        XCTAssertNotNil(cache.state(forKey: "k3"))
    }

    // MARK: - Helpers

    private func projectFeed(_ pageJSON: String) -> ThreadFeedSource? {
        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: pageJSON, activeMarkdownOverride: nil)
        return LiveGoatCoreClientFeedProjection.projectFeedSource(
            json: pageJSON,
            messages: projected.messages,
            isStreamingActive: false
        )
    }

    private func activity(in feed: ThreadFeedSource, id: String) -> ThreadFeedActivity? {
        feed.entries.compactMap { entry -> ThreadFeedActivity? in
            if case .activity(let act) = entry, act.id == id { return act }
            return nil
        }.first
    }
}

private final class LockedCounter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    func increment() { lock.withLock { count += 1 } }
    var value: Int { lock.withLock { count } }
}
