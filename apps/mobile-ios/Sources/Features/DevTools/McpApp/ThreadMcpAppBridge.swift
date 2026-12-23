import Foundation

/// Authorizes the app's requests against the producing item and current conversation.
@MainActor
final class ThreadMcpAppBridge {
    let client: any GoatCoreMcpAppClient
    let target: GoatMcpAppTarget
    let conversationID: String
    let gates: ThreadMcpAppGates
    let binding: @MainActor () -> String?
    let send: @MainActor (String) async throws -> Void
    let open: @MainActor (URL) async -> Bool
    let share: @MainActor (Data, String, String?) async throws -> Bool

    init(client: any GoatCoreMcpAppClient, target: GoatMcpAppTarget, server: String, conversationID: String,
         binding: @escaping @MainActor () -> String?, confirm: @escaping @MainActor (ThreadMcpAppConfirmation) async -> Bool,
         send: @escaping @MainActor (String) async throws -> Void, open: @escaping @MainActor (URL) async -> Bool,
         share: @escaping @MainActor (Data, String, String?) async throws -> Bool) {
        self.client = client; self.target = target; self.conversationID = conversationID
        self.binding = binding; self.gates = ThreadMcpAppGates(server: server, confirm: confirm)
        self.send = send; self.open = open; self.share = share
    }

    func object(_ data: Data) throws -> [String: Any] {
        guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw ThreadMcpAppHostRefusal(message: "Invalid response from host.")
        }
        return object
    }

    private func currentBinding() throws -> String {
        guard let current = binding() else { throw ThreadMcpAppHostRefusal(message: "The app is no longer active.") }
        return current
    }
    private func requireBinding(_ expected: String) throws {
        guard binding() == expected else { throw ThreadMcpAppHostRefusal(message: "The app is no longer active.") }
    }

    func callTool(_ name: String, arguments: [String: Any]) async throws -> [String: Any] {
        let original = try currentBinding()
        let info = try object(await client.mcpAppRequest(target, .toolInfo(name: name)))
        try requireBinding(original)
        guard let callableValue = info["callable"] as? NSNumber, CFGetTypeID(callableValue) == CFBooleanGetTypeID(),
              let readOnlyValue = info["readOnly"] as? NSNumber, CFGetTypeID(readOnlyValue) == CFBooleanGetTypeID() else {
            throw ThreadMcpAppHostRefusal(message: "Invalid tool information.")
        }
        let callable = callableValue.boolValue, readOnly = readOnlyValue.boolValue
        try await gates.authorizeTool(name: name, title: info["title"] as? String, arguments: arguments,
                                      callable: callable, readOnly: readOnly)
        try requireBinding(original)
        let data = try JSONSerialization.data(withJSONObject: arguments)
        return try object(await client.mcpAppRequest(target, .callTool(name: name, arguments: data)))
    }

    func readResource(_ uri: String) async throws -> [String: Any] {
        let original = try currentBinding()
        let result = try object(await client.mcpAppRequest(target, .readResource(uri: uri)))
        try requireBinding(original)
        return result
    }

    func openLink(_ text: String) async throws {
        let original = try currentBinding()
        guard let url = try await gates.authorizeLink(text) else {
            throw ThreadMcpAppHostRefusal(message: "The link could not be opened.")
        }
        try requireBinding(original)
        guard await open(url) else { throw ThreadMcpAppHostRefusal(message: "The link could not be opened.") }
    }

    func sendMessage(_ text: String) async throws {
        guard let original = binding() else { throw ThreadMcpAppHostRefusal(message: "The conversation changed. Try again.") }
        try await gates.authorizeMessage(text, binding: original, currentBinding: binding)
        try await send(text)
    }

    func updateContext(content: [Any]?, structured: [String: Any]?) async throws {
        _ = try currentBinding()
        let blocks = try content.map { try JSONSerialization.data(withJSONObject: $0) }
        let object = try structured.map { try JSONSerialization.data(withJSONObject: $0) }
        _ = try await client.mcpAppRequest(target, .updateModelContext(conversationThreadID: conversationID, content: blocks, structuredContent: object))
    }

    func download(_ files: [ThreadMcpAppDownload]) async throws {
        let original = try currentBinding()
        try await gates.authorizeDownload(names: files.map(\.name))
        try requireBinding(original)
        for file in files {
            try requireBinding(original)
            let bytes: Data
            switch file.source {
            case .embedded(let data): bytes = data
            case .link(let uri):
                let resource = try await readResource(uri)
                guard let content = (resource["contents"] as? [Any])?.first,
                      let data = ThreadMcpAppHost.resourceBytes(content) else {
                    throw ThreadMcpAppHostRefusal(message: "\(file.name) has no contents.")
                }
                bytes = data
            }
            try gates.checkDownloadSize(bytes.count, name: file.name)
            try requireBinding(original)
            guard try await share(bytes, file.name, file.mimeType) else { throw ThreadMcpAppHostRefusal(message: "Sharing is not available on this device.") }
        }
    }

    func options(sandbox: [String: Any], post: @escaping @MainActor (Data) -> Void,
                 context: @escaping @MainActor () -> [String: Any],
                 sizeChanged: @escaping @MainActor (Double?, Double?) -> Void,
                 isUserActive: @escaping @MainActor () -> Bool,
                 requestDisplayMode: @escaping @MainActor (ThreadMcpAppDisplayMode) async -> ThreadMcpAppDisplayMode,
                 teardown: @escaping @MainActor () -> Void) -> ThreadMcpAppHostOptions {
        ThreadMcpAppHostOptions(
            hostVersion: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.0.0",
            sandbox: sandbox, post: post, hostContext: context,
            callTool: { try await self.callTool($0, arguments: $1) },
            readResource: { try await self.readResource($0) },
            openLink: { try await self.openLink($0) },
            sendMessage: { try await self.sendMessage($0) },
            updateModelContext: { try await self.updateContext(content: $0, structured: $1) },
            requestDisplayMode: requestDisplayMode,
            downloadFile: { try await self.download($0) },
            onRequestTeardown: teardown, onSizeChanged: sizeChanged, isUserActive: isUserActive
        )
    }
}
