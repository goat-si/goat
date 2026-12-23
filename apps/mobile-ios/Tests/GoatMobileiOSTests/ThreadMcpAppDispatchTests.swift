#if canImport(WebKit)
import JavaScriptCore
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadMcpAppDispatchTests: XCTestCase {
    /// Execute the demo's own onclick handlers. This exercises dispatch after hit testing, not WebKit layout.
    func testPreviewButtonsDispatchOnlyTheirOwnConfirmationAndEffect() async throws {
        let client = PreviewGoatCoreClient()
        let target = GoatMcpAppTarget(threadID: "thr-ios-scaffold", itemID: "preview-mcp-tool", environmentID: nil)
        let asset = try await client.mcpAppAssetURL(threadID: target.threadID, environmentID: nil, attachmentID: "preview-mcp-html")
        let html = try String(contentsOf: asset.url, encoding: .utf8)
        let script = try XCTUnwrap(html.components(separatedBy: "<script>").dropFirst().first?.components(separatedBy: "</script>").first)
        let js = try XCTUnwrap(JSContext())
        js.exceptionHandler = { _, error in XCTFail(error?.toString() ?? "Script failed") }
        // The outer relay and the preview iframe have separate globals, as they do in WebKit.
        let outer = try XCTUnwrap(JSContext())
        outer.exceptionHandler = js.exceptionHandler
        outer.evaluateScript("""
            let listener, envelope;
            const frame = {contentWindow: {}, addEventListener() {}};
            const document = {getElementById: () => frame}, navigator = {};
            const window = {
                addEventListener: (_, handler) => listener = handler,
                webkit: {messageHandlers: {mcpRelay: {postMessage: body => envelope = body}}}
            };
            """)
        outer.evaluateScript(ThreadMcpAppDocument.relay(secret: "test", generation: 1, asset: asset.url))
        js.evaluateScript("""
            const buttons = {}, document = {querySelector: key => buttons[key] ??= {}};
            const window = {addEventListener() {}};
            let posted;
            const parent = {postMessage: m => posted = JSON.stringify(m)};
            """)
        js.evaluateScript(script)

        var prompts: [ThreadMcpAppConfirmation] = []
        var effects: [String] = []
        for accept in [false, true] {
            let bridge = ThreadMcpAppBridge(client: client, target: target, server: "Preview", conversationID: target.threadID,
                binding: { "current" }, confirm: { prompts.append($0); return accept },
                send: { effects.append($0) }, open: { effects.append($0.absoluteString); return true },
                share: { _, name, _ in effects.append(name); return true })
            var replies: [Data] = []
            let host = ThreadMcpAppHost(options: bridge.options(sandbox: [:], post: { replies.append($0) },
                context: { [:] }, sizeChanged: { _, _ in }, isUserActive: { true }, requestDisplayMode: { _ in .inline }, teardown: {}))
            let coordinator = ThreadMcpAppWebCoordinator(asset: asset.url, secret: "test", generation: 1,
                onMessage: { data, _ in host.receive(data) }, onNavigated: {}, onTerminated: {})
            for (id, label, action, detail) in [
                ("save", "Save file", "Save", "preview-status.txt"),
                ("link", "Open link", "Open", "https://example.com/"),
                ("message", "Send message", "Send", "Status check from the preview app"),
                ("update", "Update status", "Allow", "Ready for review"),
            ] {
                prompts.removeAll()
                effects.removeAll()
                replies.removeAll()
                XCTAssertTrue(html.contains("<button id=\"\(id)\">\(label)</button>"))
                let json = try XCTUnwrap(js.evaluateScript("posted = null; buttons['#\(id)'].onclick(); posted")?.toString())
                outer.setObject(json, forKeyedSubscript: "payload" as NSString)
                let envelope = try XCTUnwrap(outer.evaluateScript("""
                    envelope = null;
                    listener({source: frame.contentWindow, data: JSON.parse(payload)});
                    envelope
                    """)?.toDictionary())
                coordinator.receive(body: envelope, isMainFrame: true)
                await host.settle()
                XCTAssertEqual(prompts.map(\.action), [action], id)
                XCTAssertTrue(prompts.first?.detail.contains(detail) == true, id)
                XCTAssertEqual(effects, accept && id != "update" ? [detail] : [], id)
                XCTAssertEqual(replies.count, 1, id)
                let response = try XCTUnwrap(JSONSerialization.jsonObject(with: XCTUnwrap(replies.first)) as? [String: Any])
                let request = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
                XCTAssertEqual(response["id"] as? Int, request["id"] as? Int)
                XCTAssertEqual(host.retainedRequestCount, 0)
                if id == "update" {
                    let read = try await client.mcpAppRequest(target, .callTool(name: "read_status", arguments: Data("{}".utf8)))
                    XCTAssertEqual(String(decoding: read, as: UTF8.self).contains(detail), accept)
                }
            }
        }
    }
}
#endif
