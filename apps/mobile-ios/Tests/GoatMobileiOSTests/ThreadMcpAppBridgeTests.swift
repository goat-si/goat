import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadMcpAppBridgeTests: XCTestCase {
    func testToolInfoMustBeCallable() async throws {
        let client = TestMcpClient()
        let bridge = ThreadMcpAppBridge(client: client, target: .init(threadID: "source", itemID: "item", machine: nil),
                                        server: "server", conversationID: "conversation", binding: { "binding" },
                                        confirm: { _ in true }, send: { _ in }, open: { _ in true }, share: { _, _ in true })
        do { _ = try await bridge.callTool("tool", arguments: [:]); XCTFail("tool must be refused") }
        catch { XCTAssertEqual((error as? ThreadMcpAppHostRefusal)?.message, "This app cannot call that tool.") }
        let calls = await client.calls()
        XCTAssertEqual(calls, [.toolInfo(name: "tool")])
    }

    func testNumericToolPermissionsAreRejected() async throws {
        let client = TestMcpClient(info: "{\"callable\":1,\"readOnly\":1}")
        let bridge = ThreadMcpAppBridge(client: client, target: .init(threadID: "source", itemID: "item", machine: nil),
                                        server: "server", conversationID: "conversation", binding: { "binding" },
                                        confirm: { _ in true }, send: { _ in }, open: { _ in true }, share: { _, _ in true })
        do { _ = try await bridge.callTool("tool", arguments: [:]); XCTFail("numeric permission must be rejected") }
        catch { XCTAssertEqual((error as? ThreadMcpAppHostRefusal)?.message, "Invalid tool information.") }
        let calls = await client.calls()
        XCTAssertEqual(calls, [.toolInfo(name: "tool")])
    }
}

private actor TestMcpClient: GoatCoreMcpAppClient {
    private var requests: [GoatMcpAppRequest] = []
    private let info: String
    init(info: String = "{\"callable\":false,\"readOnly\":true}") { self.info = info }
    func calls() -> [GoatMcpAppRequest] { requests }
    func mcpAppRequest(_ target: GoatMcpAppTarget, _ request: GoatMcpAppRequest) async throws -> Data {
        requests.append(request)
        return Data(info.utf8)
    }
    func mcpAppAssetURL(threadID: String, machine: GoatMcpAppMachine?, attachmentID: String) async throws -> GoatMcpAppAssetURL { throw GoatCoreError.rpcFailure(message: "unused") }
    func mcpAppToolCall(threadID: String, machine: GoatMcpAppMachine?, itemID: String, runID: String?) async throws -> GoatMcpAppToolCall { throw GoatCoreError.rpcFailure(message: "unused") }
}
