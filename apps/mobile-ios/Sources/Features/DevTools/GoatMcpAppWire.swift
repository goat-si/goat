import Foundation

/// The command parameters of the three MCP app frames, as the host decodes them (`crates/goat2-contracts/src/mcp_app.rs:17-45`,
/// `subscribe/client_frame_providers_bots.rs:741-798,1130-1144`) and RN sends them (`client-runtime/src/goat2/mcpAppMethods.ts:84-92`).
/// The transport adds `type`, `reqId` and `clientRequestId`. None of them carries `machine`: the frame goes out on the connection of
/// the machine that owns the thread (`GoatMcpAppTarget.environmentID`), because a phone may not ask a host to forward an MCP app
/// request (`crates/goat2-host-ws/src/ws/phone_policy.rs:132-140`).
public enum GoatMcpAppWire {
    public static let requestMethod = "mcp_app_request"
    public static let assetURLMethod = "create_asset_url"
    public static let turnItemMethod = "get_turn_item"

    /// `mcp_app_request {threadId, itemId, request: {op, ...}}`. Context content left nil stays absent.
    public static func requestParams(_ target: GoatMcpAppTarget, _ request: GoatMcpAppRequest) throws -> [String: Any] {
        ["threadId": target.threadID, "itemId": target.itemID, "request": try body(request)]
    }

    /// `create_asset_url {threadId, attachmentId}`; the answer's `relativeUrl` joins the host this connection reaches.
    public static func assetURLParams(threadID: String, attachmentID: String) -> [String: Any] {
        ["threadId": threadID, "attachmentId": attachmentID]
    }

    /// `get_turn_item {threadId, itemId, runId?}`: the producing tool call.
    public static func turnItemParams(threadID: String, itemID: String, runID: String?) -> [String: Any] {
        var params: [String: Any] = ["threadId": threadID, "itemId": itemID]
        if let runID, !runID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            params["runId"] = runID
        }
        return params
    }

    private static func body(_ request: GoatMcpAppRequest) throws -> [String: Any] {
        switch request {
        case .callTool(let name, let arguments):
            guard let object = try JSONSerialization.jsonObject(with: arguments) as? [String: Any] else {
                throw GoatCoreError.mcpAppRefused(reason: "request-failed")
            }
            return ["op": "call_tool", "name": name, "arguments": object]
        case .toolInfo(let name):
            return ["op": "tool_info", "name": name]
        case .readResource(let uri):
            return ["op": "read_resource", "uri": uri]
        case .updateModelContext(let conversation, let content, let structured):
            var body: [String: Any] = ["op": "update_model_context", "conversationThreadId": conversation]
            if let content { body["content"] = try JSONSerialization.jsonObject(with: content, options: .fragmentsAllowed) }
            if let structured { body["structuredContent"] = try JSONSerialization.jsonObject(with: structured, options: .fragmentsAllowed) }
            return body
        }
    }
}
