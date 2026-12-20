import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Independent review P1-3 on #6703: the MCP app frames must not carry `machine`; a paired phone's host refuses it
/// (`crates/goat2-host-ws/src/ws/phone_policy.rs:132-140`). Shapes follow `crates/goat2-contracts/src/mcp_app.rs:17-45` and
/// RN `client-runtime/src/goat2/mcpAppMethods.ts:84-92`.
final class GoatMcpAppWireTests: XCTestCase {
    private let target = GoatMcpAppTarget(threadID: "thr-source", itemID: "item-1", environmentID: "env-remote")

    private func json(_ object: Any) throws -> String {
        String(decoding: try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]), as: UTF8.self)
    }

    func testRequestFramesNameTheThreadAndItemAndNeverAMachine() throws {
        let call = try GoatMcpAppWire.requestParams(target, .callTool(name: "update_status", arguments: Data(#"{"status":"Ready"}"#.utf8)))
        XCTAssertEqual(try json(call),
                       #"{"itemId":"item-1","request":{"arguments":{"status":"Ready"},"name":"update_status","op":"call_tool"},"threadId":"thr-source"}"#)
        XCTAssertEqual(try json(GoatMcpAppWire.requestParams(target, .toolInfo(name: "read_status"))),
                       #"{"itemId":"item-1","request":{"name":"read_status","op":"tool_info"},"threadId":"thr-source"}"#)
        XCTAssertEqual(try json(GoatMcpAppWire.requestParams(target, .readResource(uri: "ui://app/data"))),
                       #"{"itemId":"item-1","request":{"op":"read_resource","uri":"ui:\/\/app\/data"},"threadId":"thr-source"}"#)
        for params in [call, try GoatMcpAppWire.requestParams(target, .toolInfo(name: "x"))] {
            XCTAssertFalse(try json(params).contains("machine"), "the machine picks the connection; it is not a frame field")
            XCTAssertFalse(try json(params).contains("env-remote"))
        }
    }

    func testContextUpdateKeepsAbsentFieldsAbsent() throws {
        let cleared = try GoatMcpAppWire.requestParams(target, .updateModelContext(conversationThreadID: "thr-conv", content: nil, structuredContent: nil))
        XCTAssertEqual(try json(cleared),
                       #"{"itemId":"item-1","request":{"conversationThreadId":"thr-conv","op":"update_model_context"},"threadId":"thr-source"}"#)
        let filled = try GoatMcpAppWire.requestParams(target, .updateModelContext(
            conversationThreadID: "thr-conv", content: Data(#"[{"type":"text","text":"hi"}]"#.utf8), structuredContent: Data(#"{"a":1}"#.utf8)))
        XCTAssertEqual(try json(filled),
                       #"{"itemId":"item-1","request":{"content":[{"text":"hi","type":"text"}],"conversationThreadId":"thr-conv","op":"update_model_context","structuredContent":{"a":1}},"threadId":"thr-source"}"#)
    }

    func testAssetAndProducingCallFramesCarryNoMachine() throws {
        XCTAssertEqual(try json(GoatMcpAppWire.assetURLParams(threadID: "thr-source", attachmentID: "att-1")),
                       #"{"attachmentId":"att-1","threadId":"thr-source"}"#)
        XCTAssertEqual(try json(GoatMcpAppWire.turnItemParams(threadID: "thr-source", itemID: "item-1", runID: nil)),
                       #"{"itemId":"item-1","threadId":"thr-source"}"#)
        XCTAssertEqual(try json(GoatMcpAppWire.turnItemParams(threadID: "thr-source", itemID: "item-1", runID: "run-2")),
                       #"{"itemId":"item-1","runId":"run-2","threadId":"thr-source"}"#)
        XCTAssertEqual([GoatMcpAppWire.requestMethod, GoatMcpAppWire.assetURLMethod, GoatMcpAppWire.turnItemMethod],
                       ["mcp_app_request", "create_asset_url", "get_turn_item"])
    }
}
