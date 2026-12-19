import XCTest
@testable import GoatMobileiOSCore

/// The MCP app host, ported case by case from RN `client-runtime/src/mcpApps/host.test.ts` plus the plan's limits.
@MainActor
final class ThreadMcpAppHostTests: XCTestCase {
    private final class Harness {
        var sent: [[String: Any]] = []
        var theme = "dark"
        var displayModes = ["inline"]
        var sizes: [(Double?, Double?)] = []
        var teardownRequests = 0
        var downloads: [[ThreadMcpAppDownload]] = []
        var messages: [String] = []
        var contexts: [([Any]?, [String: Any]?)] = []
    }

    private func makeHost(
        _ harness: Harness,
        callTool: (@MainActor (String, [String: Any]) async throws -> [String: Any])? = nil,
        download: (@MainActor ([ThreadMcpAppDownload]) async throws -> Void)? = nil,
        teardownTimeout: Duration = .seconds(2)
    ) -> ThreadMcpAppHost {
        ThreadMcpAppHost(options: ThreadMcpAppHostOptions(
            hostVersion: "1.0.0",
            sandbox: ["csp": ["connectDomains": ["https://api.weather.test"]]],
            post: { data in harness.sent.append((try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]) },
            hostContext: {
                ["theme": harness.theme, "displayMode": "inline", "availableDisplayModes": harness.displayModes, "platform": "mobile"]
            },
            callTool: callTool ?? { name, _ in ["content": [["type": "text", "text": "called \(name)"]]] },
            readResource: { _ in ["contents": [Any]()] },
            openLink: { _ in },
            sendMessage: { harness.messages.append($0) },
            updateModelContext: { harness.contexts.append(($0, $1)) },
            requestDisplayMode: { $0 },
            downloadFile: download ?? { harness.downloads.append($0) },
            onRequestTeardown: { harness.teardownRequests += 1 },
            onSizeChanged: { harness.sizes.append(($0, $1)) },
            teardownTimeout: teardownTimeout
        ))
    }

    private func send(_ host: ThreadMcpAppHost, _ message: [String: Any]) {
        host.receive(try! JSONSerialization.data(withJSONObject: message))
    }

    private func initialize(_ host: ThreadMcpAppHost, capabilities: [String: Any] = [:]) {
        send(host, ["jsonrpc": "2.0", "id": "init", "method": "ui/initialize", "params": ["appCapabilities": capabilities]])
        send(host, ["jsonrpc": "2.0", "method": "ui/notifications/initialized"])
    }

    private func response(_ harness: Harness, id: String) -> [String: Any]? {
        harness.sent.first { ($0["id"] as? String) == id }
    }

    func testUnmountSendsOneBestEffortTeardown() {
        let harness = Harness()
        let host = makeHost(harness)
        initialize(host)
        host.teardownWithoutWaiting()
        host.teardownWithoutWaiting()
        XCTAssertEqual(harness.sent.filter { $0["method"] as? String == "ui/resource-teardown" }.count, 1)
        XCTAssertTrue(host.disposed)
    }

    func testInitializesThenReplaysTheToolInputAndResult() {
        let harness = Harness()
        let host = makeHost(harness)
        host.setToolCall(arguments: ["city": "Oslo"], result: ["content": [["type": "text", "text": "Sunny"]]])
        send(host, ["jsonrpc": "2.0", "id": 1, "method": "ui/initialize", "params": ["protocolVersion": "2026-01-26"]])
        XCTAssertEqual(harness.sent.count, 1)
        let result = harness.sent[0]["result"] as? [String: Any]
        XCTAssertEqual(result?["protocolVersion"] as? String, "2026-01-26")
        let capabilities = result?["hostCapabilities"] as? [String: Any]
        XCTAssertNotNil(capabilities?["serverTools"])
        XCTAssertNotNil((capabilities?["sandbox"] as? [String: Any])?["csp"])
        XCTAssertEqual((result?["hostContext"] as? [String: Any])?["displayMode"] as? String, "inline")
        send(host, ["jsonrpc": "2.0", "method": "ui/notifications/initialized", "params": [String: Any]()])
        XCTAssertEqual(harness.sent.dropFirst().map { $0["method"] as? String }, ["ui/notifications/tool-input", "ui/notifications/tool-result"])
        XCTAssertEqual((harness.sent[1]["params"] as? [String: Any])?["arguments"] as? [String: String], ["city": "Oslo"])
    }

    func testDropsNullFieldsAndBlocksTheSDKRejects() async {
        let harness = Harness()
        let host = makeHost(harness, callTool: { _, _ in ["content": [["type": "image", "mimeType": "image/png"]], "structuredContent": NSNull(), "_meta": NSNull()] })
        initialize(host)
        host.setToolCall(arguments: [:], result: ["content": [["type": "text", "text": "t"]], "structuredContent": ["time": "t"], "_meta": NSNull()])
        send(host, ["jsonrpc": "2.0", "id": "2", "method": "tools/call", "params": ["name": "get-time"]])
        await host.settle()
        let toolResult = harness.sent.first { $0["method"] as? String == "ui/notifications/tool-result" }?["params"] as? [String: Any]
        XCTAssertNotNil(toolResult?["structuredContent"])
        XCTAssertNil(toolResult?["_meta"])
        let call = response(harness, id: "2")?["result"] as? [String: Any]
        XCTAssertEqual((call?["content"] as? [Any])?.count, 0, "an image block without its bytes is dropped")
        XCTAssertNil(call?["structuredContent"])
    }

    func testALaterResultArrivesWithoutRepeatingTheInput() {
        let harness = Harness()
        let host = makeHost(harness)
        initialize(host)
        host.setToolCall(arguments: ["q": 1], result: nil)
        host.setToolCall(arguments: ["q": 2], result: ["content": [["type": "text", "text": "done"]]])
        host.setToolCall(arguments: ["q": 3], result: ["content": [["type": "text", "text": "again"]]])
        let methods = harness.sent.compactMap { $0["method"] as? String }
        XCTAssertEqual(methods.filter { $0 == "ui/notifications/tool-input" }.count, 1)
        XCTAssertEqual(methods.filter { $0 == "ui/notifications/tool-result" }.count, 1, "one result only")
    }

    func testUIMessageAcceptsOneBlockOrAnArray() async {
        let harness = Harness()
        let host = makeHost(harness)
        initialize(host)
        send(host, ["jsonrpc": "2.0", "id": "a", "method": "ui/message", "params": ["role": "user", "content": ["type": "text", "text": "Hi"]]])
        send(host, ["jsonrpc": "2.0", "id": "b", "method": "ui/message", "params": ["role": "user", "content": [["type": "text", "text": "One"], ["type": "text", "text": "Two"]]]])
        send(host, ["jsonrpc": "2.0", "id": "c", "method": "ui/message", "params": ["role": "assistant", "content": ["type": "text", "text": "x"]]])
        await host.settle()
        XCTAssertEqual(harness.messages, ["Hi", "One\nTwo"])
        XCTAssertEqual((response(harness, id: "c")?["error"] as? [String: Any])?["code"] as? Int, -32602)
    }

    func testContextThatChangedDuringInitializationCatchesUp() {
        let harness = Harness()
        let host = makeHost(harness)
        send(host, ["jsonrpc": "2.0", "id": "init", "method": "ui/initialize", "params": [String: Any]()])
        harness.theme = "light"
        send(host, ["jsonrpc": "2.0", "method": "ui/notifications/initialized"])
        let changed = harness.sent.first { $0["method"] as? String == "ui/notifications/host-context-changed" }
        XCTAssertEqual((changed?["params"] as? [String: Any])?["theme"] as? String, "light")
        XCTAssertNil((changed?["params"] as? [String: Any])?["platform"], "only changed keys")
    }

    func testToolRefusalIsAJSONRPCError() async {
        let harness = Harness()
        let host = makeHost(harness, callTool: { _, _ in throw ThreadMcpAppHostRefusal(message: "Declined by the user.") })
        initialize(host)
        send(host, ["jsonrpc": "2.0", "id": "t", "method": "tools/call", "params": ["name": "delete", "arguments": ["id": 1]]])
        await host.settle()
        let error = response(harness, id: "t")?["error"] as? [String: Any]
        XCTAssertEqual(error?["code"] as? Int, -32000)
        XCTAssertEqual(error?["message"] as? String, "Declined by the user.")
    }

    func testMalformedRequestsAndUnknownMethods() {
        let harness = Harness()
        let host = makeHost(harness)
        initialize(host)
        send(host, ["jsonrpc": "2.0", "id": "1", "method": "tools/call", "params": ["name": " "]])
        send(host, ["jsonrpc": "2.0", "id": "2", "method": "resources/read", "params": [String: Any]()])
        send(host, ["jsonrpc": "2.0", "id": "3", "method": "ui/open-link", "params": ["url": "javascript:alert(1)"]])
        send(host, ["jsonrpc": "2.0", "id": "4", "method": "nope"])
        send(host, ["jsonrpc": "1.0", "id": "5", "method": "ping"])
        send(host, ["jsonrpc": "2.0", "id": true, "method": "ping"])
        XCTAssertEqual((response(harness, id: "1")?["error"] as? [String: Any])?["code"] as? Int, -32602)
        XCTAssertEqual((response(harness, id: "2")?["error"] as? [String: Any])?["code"] as? Int, -32602)
        XCTAssertEqual((response(harness, id: "3")?["error"] as? [String: Any])?["code"] as? Int, -32602)
        XCTAssertEqual((response(harness, id: "4")?["error"] as? [String: Any])?["code"] as? Int, -32601)
        XCTAssertNil(response(harness, id: "5"), "not JSON-RPC 2.0")
        XCTAssertFalse(harness.sent.contains { $0["id"] is Bool }, "a boolean is not an id")
    }

    /// Over 256 KiB the host answers before parsing anything, so it cannot know the id: the reply carries `id: null` and a fixed
    /// message (independent review P1-5 fix-check; RN reads the id first because a JavaScript object crosses unparsed).
    func testAMessageOver256KiBIsRefusedWithoutParsing() {
        let harness = Harness()
        let host = makeHost(harness)
        initialize(host)
        send(host, ["jsonrpc": "2.0", "id": "big", "method": "tools/call", "params": ["name": "x", "arguments": ["blob": String(repeating: "a", count: 300 * 1024)]]])
        XCTAssertNil(response(harness, id: "big"), "the id is never read from an oversized message")
        let reply = harness.sent.last
        XCTAssertTrue(reply?["id"] is NSNull)
        XCTAssertEqual((reply?["error"] as? [String: Any])?["code"] as? Int, -32600)
        XCTAssertEqual((reply?["error"] as? [String: Any])?["message"] as? String, "Message too large.")
    }

    /// A request id of several megabytes is refused natively without being parsed or echoed.
    func testAHugeRequestIdIsNeverParsedOrEchoed() {
        var posted: [Data] = []
        let host = ThreadMcpAppHost(options: ThreadMcpAppHostOptions(
            hostVersion: "1", sandbox: [:], post: { posted.append($0) }, hostContext: { [:] }, callTool: { _, _ in [:] },
            readResource: { _ in [:] }, openLink: { _ in }, sendMessage: { _ in }, updateModelContext: { _, _ in },
            requestDisplayMode: { $0 }, downloadFile: { _ in }, onRequestTeardown: {}, onSizeChanged: { _, _ in }))
        let hugeID = String(repeating: "x", count: 4 * 1024 * 1024)
        host.receive(Data(#"{"jsonrpc":"2.0","method":"ping","id":""#.utf8) + Data(hugeID.utf8) + Data(#""}"#.utf8))
        host.reject(hugeID, .tooLarge)
        XCTAssertEqual(posted.count, 2)
        for data in posted {
            XCTAssertLessThan(data.count, 200, "a fixed reply, never the id")
            let reply = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
            XCTAssertTrue(reply?["id"] is NSNull)
        }
    }

    /// A message within the size limit whose string id is longer than 256 characters gets a fixed error with `id: null`.
    func testALongRequestIdIsRefusedWithoutEcho() {
        let harness = Harness()
        let host = makeHost(harness)
        initialize(host)
        let longID = String(repeating: "y", count: 1_000)
        send(host, ["jsonrpc": "2.0", "id": longID, "method": "ping"])
        XCTAssertNil(response(harness, id: longID))
        let reply = harness.sent.last
        XCTAssertTrue(reply?["id"] is NSNull)
        XCTAssertEqual((reply?["error"] as? [String: Any])?["message"] as? String, "Invalid request id.")
    }

    func testTheSeventeenthRequestInFlightIsRefusedAndNothingPostsAfterDispose() async {
        let harness = Harness()
        var release: CheckedContinuation<Void, Never>?
        let gate = Task { @MainActor in await withCheckedContinuation { release = $0 } }
        let host = makeHost(harness, callTool: { _, _ in await gate.value; return ["content": [Any]()] })
        initialize(host)
        for index in 0..<17 {
            send(host, ["jsonrpc": "2.0", "id": "r\(index)", "method": "tools/call", "params": ["name": "slow"]])
        }
        XCTAssertEqual((response(harness, id: "r16")?["error"] as? [String: Any])?["message"] as? String, "Too many requests in flight.")
        host.dispose()
        let before = harness.sent.count
        while release == nil { await Task.yield() }
        release?.resume()
        await host.settle()
        XCTAssertEqual(harness.sent.count, before, "a disposed host posts nothing")
    }

    func testInlineOnlyHostKeepsTheModeAndAnswersWithIt() async {
        let harness = Harness()
        let host = makeHost(harness)
        initialize(host, capabilities: ["availableDisplayModes": ["inline", "fullscreen"]])
        send(host, ["jsonrpc": "2.0", "id": "m", "method": "ui/request-display-mode", "params": ["mode": "fullscreen"]])
        await host.settle()
        XCTAssertEqual((response(harness, id: "m")?["result"] as? [String: Any])?["mode"] as? String, "inline")
    }

    func testModelContextAndDownloads() async {
        let harness = Harness()
        let host = makeHost(harness)
        initialize(host)
        send(host, ["jsonrpc": "2.0", "id": "c", "method": "ui/update-model-context", "params": ["content": [["type": "text", "text": "ctx"]]]])
        send(host, ["jsonrpc": "2.0", "id": "bad", "method": "ui/update-model-context", "params": ["content": "text"]])
        send(host, ["jsonrpc": "2.0", "id": "d", "method": "ui/download-file", "params": ["contents": [
            ["type": "resource", "resource": ["uri": "ui://a/report.csv", "text": "a,b"]],
            ["type": "resource_link", "uri": "https://x.dev/files/q?:1.pdf#p", "name": ""],
        ]]])
        await host.settle()
        XCTAssertEqual(harness.contexts.count, 1)
        XCTAssertEqual((response(harness, id: "bad")?["error"] as? [String: Any])?["code"] as? Int, -32602)
        XCTAssertEqual(harness.downloads.first?.map(\.name), ["report.csv", "q"])
        XCTAssertEqual(harness.downloads.first?.first?.source, .embedded(Data("a,b".utf8)))
    }

    func testADeclinedDownloadAnswersIsError() async {
        let harness = Harness()
        let host = makeHost(harness, download: { _ in throw ThreadMcpAppHostRefusal(message: "Declined by the user.") })
        initialize(host)
        send(host, ["jsonrpc": "2.0", "id": "d", "method": "ui/download-file", "params": ["contents": [["type": "resource", "resource": ["uri": "ui://a/x.txt", "text": "x"]]]]])
        await host.settle()
        XCTAssertEqual((response(harness, id: "d")?["result"] as? [String: Any])?["isError"] as? Bool, true)
    }

    func testDownloadNamesAreSanitized() {
        XCTAssertEqual(ThreadMcpAppHost.downloadName(uri: nil, name: "a/b:c*.txt"), "a-b-c-.txt")
        XCTAssertEqual(ThreadMcpAppHost.downloadName(uri: "https://x.dev/dir/file.zip?x=1", name: nil), "file.zip")
        XCTAssertEqual(ThreadMcpAppHost.downloadName(uri: nil, name: String(repeating: "n", count: 300)).count, 200)
        XCTAssertEqual(ThreadMcpAppHost.downloadName(uri: 7, name: "  "), "download")
    }

    func testTeardownEndsOnTheReplyOrTheTimeout() async {
        let harness = Harness()
        let host = makeHost(harness, teardownTimeout: .milliseconds(50))
        initialize(host)
        let replying = Task { @MainActor in
            while !harness.sent.contains(where: { $0["method"] as? String == "ui/resource-teardown" }) { await Task.yield() }
            let id = harness.sent.last { $0["method"] as? String == "ui/resource-teardown" }?["id"] as? String ?? ""
            self.send(host, ["jsonrpc": "2.0", "id": id, "result": [String: Any]()])
        }
        await host.teardown()
        await replying.value
        XCTAssertTrue(host.disposed)
        let silent = makeHost(Harness(), teardownTimeout: .milliseconds(20))
        initialize(silent)
        await silent.teardown()
        XCTAssertTrue(silent.disposed, "no reply: the timeout ends it")
        let fresh = makeHost(Harness())
        await fresh.teardown()
        XCTAssertTrue(fresh.disposed, "before initialization it ends at once")
    }

    /// Plan audit round 3: two teardowns at once share one request and both return.
    func testOverlappingTeardownsShareOneRequest() async {
        let harness = Harness()
        let host = makeHost(harness, teardownTimeout: .milliseconds(30))
        initialize(host)
        async let first: Void = host.teardown()
        async let second: Void = host.teardown()
        _ = await (first, second)
        XCTAssertTrue(host.disposed)
        XCTAssertEqual(harness.sent.filter { $0["method"] as? String == "ui/resource-teardown" }.count, 1)
    }

    func testSizeAndTeardownNotifications() {
        let harness = Harness()
        let host = makeHost(harness)
        initialize(host)
        send(host, ["jsonrpc": "2.0", "method": "ui/notifications/size-changed", "params": ["height": 240]])
        send(host, ["jsonrpc": "2.0", "method": "ui/notifications/size-changed", "params": ["height": true]])
        send(host, ["jsonrpc": "2.0", "method": "ui/notifications/request-teardown"])
        XCTAssertEqual(harness.sizes.count, 1)
        XCTAssertEqual(harness.sizes.first?.1, 240)
        XCTAssertEqual(harness.teardownRequests, 1)
    }

    /// Independent review P1-5 on #6703: an app that floods `request-teardown` gets one teardown, not one task per message.
    /// The relay refuses an oversized or non-JSON request before it reaches native code; the host answers its id
    /// (RN `host.ts:413-422`: -32602 for non-JSON params, -32600 over 256 KiB).
    func testARelayRejectionAnswersTheRequest() {
        let harness = Harness()
        let host = makeHost(harness)
        host.reject("big", .tooLarge)
        host.reject(7, .notJSON)
        XCTAssertEqual((response(harness, id: "big")?["error"] as? [String: Any])?["code"] as? Int, -32600)
        XCTAssertEqual((response(harness, id: "big")?["error"] as? [String: Any])?["message"] as? String, "Message too large.")
        let notJSON = harness.sent.first { ($0["id"] as? Int) == 7 }?["error"] as? [String: Any]
        XCTAssertEqual(notJSON?["code"] as? Int, -32602)
        XCTAssertEqual(notJSON?["message"] as? String, "Params must be JSON.")
    }

    func testATeardownRequestFloodAsksTheScreenOnce() {
        let harness = Harness()
        let host = makeHost(harness)
        initialize(host)
        for _ in 0..<500 { send(host, ["jsonrpc": "2.0", "method": "ui/notifications/request-teardown"]) }
        XCTAssertEqual(harness.teardownRequests, 1)
    }

    /// C4 review P2: a finished request leaves nothing behind in the host (RN keeps no completed requests, host.ts:204-220).
    func testAFinishedRequestIsNotRetained() async {
        let harness = Harness()
        let host = makeHost(harness)
        initialize(host)
        for index in 0..<5 {
            send(host, ["jsonrpc": "2.0", "id": "p\(index)", "method": "resources/read", "params": ["uri": "ui://x"]])
        }
        var spins = 0
        while harness.sent.filter({ (($0["id"] as? String) ?? "").hasPrefix("p") }).count < 5, spins < 10_000 {
            await Task.yield()
            spins += 1
        }
        XCTAssertEqual(harness.sent.filter { (($0["id"] as? String) ?? "").hasPrefix("p") }.count, 5, "every request answered")
        await Task.yield()
        XCTAssertEqual(host.retainedRequestCount, 0)
    }
}
