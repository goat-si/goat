import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class PreviewMcpAppTests: XCTestCase {
    func testScaffoldIncludesPreviewAppAndDistinctTools() async throws {
        let client = PreviewGoatCoreClient()
        let detail = try await client.loadThreadDetail(threadID: "thr-ios-scaffold", machineID: nil)
        let refs = detail.feed?.entries.compactMap { entry -> GoatMcpAppReference? in
            guard case .item(let item) = entry, case .mcpApp(_, _, let reference) = item.content else { return nil }
            return reference
        } ?? []
        let app = try XCTUnwrap(refs.first)
        let target = GoatMcpAppTarget(threadID: app.sourceThreadID, itemID: app.itemID, environmentID: nil)
        let read = try await client.mcpAppRequest(target, .toolInfo(name: "read_status"))
        let write = try await client.mcpAppRequest(target, .toolInfo(name: "update_status"))
        let readInfo = try XCTUnwrap(JSONSerialization.jsonObject(with: read) as? [String: Any])
        let writeInfo = try XCTUnwrap(JSONSerialization.jsonObject(with: write) as? [String: Any])
        XCTAssertEqual(readInfo["readOnly"] as? Bool, true)
        XCTAssertEqual(writeInfo["readOnly"] as? Bool, false)
        _ = try await client.mcpAppRequest(target, .callTool(name: "update_status", arguments: Data("{\"status\":\"Checked\"}".utf8)))
        let result = try await client.mcpAppRequest(target, .callTool(name: "read_status", arguments: Data("{}".utf8)))
        let resultJSON = try XCTUnwrap(JSONSerialization.jsonObject(with: result) as? [String: Any])
        let blocks = try XCTUnwrap(resultJSON["content"] as? [[String: Any]])
        XCTAssertEqual(blocks.first?["text"] as? String, "Checked")
        let url = try await client.mcpAppAssetURL(threadID: app.sourceThreadID, environmentID: nil, attachmentID: app.attachmentID)
        XCTAssertEqual(url.url.scheme, "data")
    }

    @MainActor
    func testAnAppMessageQueuesWithoutTouchingTheComposerDraft() async throws {
        let client = PreviewGoatCoreClient()
        let detail = try await client.loadThreadDetail(threadID: "thr-ios-scaffold", machineID: nil)
        let model = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: detail.summary.machineID, client: client)
        await model.load()
        model.draftText = "existing draft"
        try await model.queueMcpAppMessage("app message")
        XCTAssertEqual(model.draftText, "existing draft")
        XCTAssertTrue(model.outboxEntries.contains { $0.text == "app message" })
    }
}
