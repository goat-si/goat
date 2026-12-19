import Foundation

extension PreviewGoatCoreClient: GoatCoreMcpAppClient, GoatCoreMachineOutboxClient {
    public func mcpAppRequest(_ target: GoatMcpAppTarget, _ request: GoatMcpAppRequest) async throws -> Data {
        guard target.threadID == "thr-ios-scaffold", target.itemID == "preview-mcp-tool" else {
            throw GoatCoreError.mcpAppRefused(reason: "not-an-app")
        }
        switch request {
        case .toolInfo(let name):
            guard ["read_status", "update_status"].contains(name) else { throw GoatCoreError.mcpAppRefused(reason: "tool-not-callable") }
            return try JSONSerialization.data(withJSONObject: ["callable": true, "readOnly": name == "read_status",
                                                               "title": name == "read_status" ? "Read status" : "Update status"])
        case .callTool(let name, let arguments):
            guard ["read_status", "update_status"].contains(name),
                  let object = try JSONSerialization.jsonObject(with: arguments) as? [String: Any] else {
                throw GoatCoreError.mcpAppRefused(reason: "tool-not-callable")
            }
            if name == "update_status" {
                guard let status = object["status"] as? String, !status.isEmpty else {
                    throw GoatCoreError.mcpAppRefused(reason: "request-failed")
                }
                lock.withLock { previewMcpStatus = status }
            }
            let text = lock.withLock { previewMcpStatus }
            return try JSONSerialization.data(withJSONObject: ["content": [["type": "text", "text": text]]])
        case .readResource:
            throw GoatCoreError.mcpAppRefused(reason: "unsupported-content")
        case .updateModelContext:
            return Data()
        }
    }

    public func mcpAppAssetURL(threadID: String, machine: GoatMcpAppMachine?, attachmentID: String) async throws -> GoatMcpAppAssetURL {
        guard threadID == "thr-ios-scaffold", attachmentID == "preview-mcp-html",
              let file = Bundle.module.url(forResource: "PreviewMcpApp", withExtension: "html") else {
            throw GoatCoreError.mcpAppRefused(reason: "not-an-app")
        }
        let bytes = try Data(contentsOf: file)
        guard let url = URL(string: "data:text/html;base64," + bytes.base64EncodedString()) else {
            throw GoatCoreError.rpcFailure(message: "Invalid preview app URL")
        }
        return GoatMcpAppAssetURL(url: url, expiresAt: .distantFuture)
    }

    public func mcpAppToolCall(threadID: String, machine: GoatMcpAppMachine?, itemID: String, runID: String?) async throws -> GoatMcpAppToolCall {
        guard threadID == "thr-ios-scaffold", itemID == "preview-mcp-tool" else { throw GoatCoreError.mcpAppRefused(reason: "not-an-app") }
        return GoatMcpAppToolCall(arguments: Data("{}".utf8), result: nil)
    }

    public func queueOutboxMessage(threadID: String, machineID: String, text: String) async throws -> OutboxMessageEntry {
        let matches = lock.withLock { snapshot.threads.contains { $0.id == threadID && $0.machineID == machineID } }
        guard matches else { throw GoatCoreError.environmentOffline(environmentID: machineID) }
        return try await queueOutboxMessage(threadID: threadID, text: text, attachments: [])
    }
}
