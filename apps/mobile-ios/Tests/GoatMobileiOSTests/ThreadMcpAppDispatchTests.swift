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
        js.evaluateScript("""
            const buttons = {}, document = {querySelector: key => buttons[key] ??= {}};
            const window = {addEventListener() {}};
            let posted;
            const parent = {postMessage: m => posted = JSON.stringify(m)};
            """)
        js.evaluateScript(script)

        var prompts: [ThreadMcpAppConfirmation] = []
        var effects: [String] = []
        var allowed = false
        let bridge = ThreadMcpAppBridge(client: client, target: target, server: "Preview", conversationID: target.threadID,
            binding: { "current" }, confirm: { prompts.append($0); return allowed },
            send: { effects.append($0) }, open: { effects.append($0.absoluteString); return true },
            share: { _, name, _ in effects.append(name); return true })
        var replies: [Data] = []
        let host = ThreadMcpAppHost(options: bridge.options(sandbox: [:], post: { replies.append($0) },
            context: { [:] }, sizeChanged: { _, _ in }, teardown: {}))
        let coordinator = ThreadMcpAppWebCoordinator(asset: asset.url, secret: "test", generation: 1,
            onMessage: { data, _ in host.receive(data) }, onNavigated: {}, onTerminated: {})
        for accept in [false, true] {
            allowed = accept
            for (id, action, detail) in [
                ("save", "Save", "preview-status.txt"),
                ("link", "Open", "https://example.com/"),
                ("message", "Send", "Status check from the preview app"),
                ("update", "Allow", "Ready for review"),
            ] {
                prompts.removeAll()
                effects.removeAll()
                replies.removeAll()
                let json = try XCTUnwrap(js.evaluateScript("buttons['#\(id)'].onclick(); posted")?.toString())
                coordinator.receive(body: ["secret": "test", "generation": 1, "source": true, "json": json], isMainFrame: true)
                await host.settle()
                XCTAssertEqual(prompts.map(\.action), [action], id)
                XCTAssertTrue(prompts.first?.detail.contains(detail) == true, id)
                XCTAssertEqual(effects, accept && id != "update" ? [detail] : [], id)
                XCTAssertEqual(replies.count, 1, id)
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
