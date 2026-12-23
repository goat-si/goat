import Foundation

/// The display modes of an MCP app (RN `McpAppDisplayMode`, `client-runtime/src/mcpApps/host.ts:14`).
enum ThreadMcpAppDisplayMode: String, Sendable {
    case inline, fullscreen, pip
}

/// A file an app asked to save (RN `McpAppDownload`, `host.ts:43-55`).
struct ThreadMcpAppDownload: Equatable, Sendable {
    enum Source: Equatable, Sendable {
        case embedded(Data)
        case link(uri: String)
    }
    let name: String
    let mimeType: String?
    let source: Source
}

/// A request the user or the host refused; its message goes back to the app as the JSON-RPC error (RN `McpAppHostRefusal`).
struct ThreadMcpAppHostRefusal: Error, Equatable {
    let message: String
}

/// What the host asks of the screen that shows the app (RN `McpAppHostOptions`, `host.ts:76-98`). JSON values are the
/// Foundation objects `JSONSerialization` produces.
@MainActor
struct ThreadMcpAppHostOptions {
    var hostVersion: String
    /// `hostCapabilities.sandbox`: the app's CSP and permissions as it declared them.
    var sandbox: [String: Any]
    /// Sends one JSON-RPC message (UTF-8 JSON text) to the app.
    var post: @MainActor (Data) -> Void
    var hostContext: @MainActor () -> [String: Any]
    var callTool: @MainActor (_ name: String, _ arguments: [String: Any]) async throws -> [String: Any]
    var readResource: @MainActor (_ uri: String) async throws -> Any
    var openLink: @MainActor (_ url: String) async throws -> Void
    var sendMessage: @MainActor (_ text: String) async throws -> Void
    /// Replaces what the app tells the agent next turn; both nil clears it.
    var updateModelContext: @MainActor (_ content: [Any]?, _ structuredContent: [String: Any]?) async throws -> Void
    var requestDisplayMode: @MainActor (ThreadMcpAppDisplayMode) async throws -> ThreadMcpAppDisplayMode
    var downloadFile: @MainActor ([ThreadMcpAppDownload]) async throws -> Void
    var onRequestTeardown: @MainActor () -> Void
    var onSizeChanged: @MainActor (_ width: Double?, _ height: Double?) -> Void
    var teardownTimeout: Duration = .seconds(2)
    /// Whether the message being received came from the person's own tap in the app. Read while `receive` runs.
    var isUserActive: @MainActor () -> Bool = { true }
}

/// The MCP Apps host for one app document: a port of RN `makeMcpAppHost` (`client-runtime/src/mcpApps/host.ts:172-490`,
/// protocol `2026-01-26`). It answers the app's JSON-RPC requests through the options, forwards its notifications, hands it the
/// producing tool call once it initializes, keeps its host context current and asks it to tear down before the document goes.
@MainActor
final class ThreadMcpAppHost {
    static let protocolVersion = "2026-01-26"
    nonisolated static let maxMessageBytes = 256 * 1024
    /// The longest string request id the host reads (the client frame id bound); a longer one is never echoed.
    nonisolated static let maxRequestIDLength = 256
    static let maxPendingRequests = 16

    let options: ThreadMcpAppHostOptions
    private(set) var initialized = false
    private(set) var disposed = false
    private var toolCall: (arguments: Any?, result: [String: Any]?)?
    private var toolCallSent = false
    private var pending = 0
    private var sentContext: [String: Any]?
    var appDisplayModes: [String]?
    private var nextHostRequestID = 0
    /// The teardown request in flight; every caller of `teardown()` waits for the same one.
    private var teardownID: String?
    private var teardownWaiters: [CheckedContinuation<Void, Never>] = []
    /// The app already asked to go away; later requests are ignored, so a flood of them costs nothing.
    private var teardownRequested = false
    /// The answer tasks still running, by token; each removes itself when it answers.
    private var requestTasks: [Int: Task<Void, Never>] = [:]
    private var nextRequestToken = 0

    init(options: ThreadMcpAppHostOptions) {
        self.options = options
    }

    // MARK: Sending

    func post(_ message: [String: Any]) {
        guard !disposed, let data = try? JSONSerialization.data(withJSONObject: message, options: [.fragmentsAllowed]) else { return }
        options.post(data)
    }

    func notify(_ method: String, _ params: Any) {
        post(["jsonrpc": "2.0", "method": method, "params": params])
    }

    func respond(_ id: Any, _ result: Any) {
        post(["jsonrpc": "2.0", "id": id, "result": result])
    }

    func fail(_ id: Any, _ code: Int, _ message: String) {
        post(["jsonrpc": "2.0", "id": id, "error": ["code": code, "message": message]])
    }

    /// A request the relay refused before it left the page (RN `host.ts:413-422`). An id that is missing or over the bound is
    /// answered as `null`, never echoed.
    enum Rejection: Equatable { case tooLarge, notJSON }
    func reject(_ id: Any?, _ rejection: Rejection) {
        let id: Any = Self.requestID(id) ?? NSNull()
        switch rejection {
        case .tooLarge: fail(id, -32600, "Message too large.")
        case .notJSON: fail(id, -32602, "Params must be JSON.")
        }
    }

    /// Runs one request, at most 16 at a time; a thrown refusal's message, or "Request failed.", answers the app.
    func answer(_ id: Any, _ run: @escaping @MainActor () async throws -> Any) {
        guard pending < Self.maxPendingRequests else {
            fail(id, -32000, "Too many requests in flight.")
            return
        }
        pending += 1
        let token = nextRequestToken
        nextRequestToken += 1
        let task = Task { @MainActor in
            do {
                let result = try await run()
                pending -= 1
                respond(id, result)
            } catch {
                pending -= 1
                fail(id, -32000, Self.errorMessage(error))
            }
            requestTasks[token] = nil
        }
        requestTasks[token] = task
    }

    /// Requests whose answer task is still running (tests check nothing outlives its answer).
    var retainedRequestCount: Int { requestTasks.count }

    /// Waits for every request in flight to answer (tests use it in place of timing).
    func settle() async {
        while !requestTasks.isEmpty {
            let tasks = Array(requestTasks.values)
            for task in tasks { await task.value }
        }
    }

    static func errorMessage(_ error: any Error) -> String {
        if let refusal = error as? ThreadMcpAppHostRefusal { return refusal.message }
        let text = (error as? any LocalizedError)?.errorDescription ?? ""
        return text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "Request failed." : text
    }

    private func sendToolCall() {
        guard initialized, let call = toolCall, !toolCallSent else { return }
        toolCallSent = true
        notify("ui/notifications/tool-input", ["arguments": (call.arguments as? [String: Any]) ?? [:]])
        if let result = call.result {
            notify("ui/notifications/tool-result", Self.normalizedToolResult(result))
        }
    }

    // MARK: Receiving

    /// One message the app posted (UTF-8 JSON text); the relay has already checked where it came from.
    func receive(_ data: Data) {
        guard !disposed else { return }
        // Checked before any parse, so the id cannot be read: the reply carries `id: null` (independent review P1-5).
        if data.count > Self.maxMessageBytes {
            fail(NSNull(), -32600, "Message too large.")
            return
        }
        guard let object = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]) as? [String: Any],
              object["jsonrpc"] as? String == "2.0" else { return }
        let id = Self.requestID(object["id"])
        let method = object["method"] as? String
        if id == nil, object["id"] is String, method != nil {
            fail(NSNull(), -32600, "Invalid request id.")
            return
        }
        guard let method else {
            if let id, object["result"] != nil || object["error"] != nil { handleResponse(id) }
            return
        }
        let params = object["params"] as? [String: Any] ?? [:]
        if let id {
            handleRequest(id: id, method: method, params: params)
        } else {
            handleNotification(method: method, params: params)
        }
    }

    /// A JSON-RPC id: a string of at most 256 characters or a finite number (never a boolean).
    static func requestID(_ value: Any?) -> Any? {
        if let string = value as? String {
            return string.utf16.prefix(maxRequestIDLength + 1).count <= maxRequestIDLength ? string : nil
        }
        if let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID(), number.doubleValue.isFinite { return number }
        return nil
    }

    private func handleNotification(method: String, params: [String: Any]) {
        switch method {
        case "ui/notifications/initialized":
            guard !initialized else { return }
            initialized = true
            sendToolCall()
            updateHostContext()
        case "ui/notifications/size-changed":
            let width = (params["width"] as? NSNumber).flatMap { CFGetTypeID($0) == CFBooleanGetTypeID() ? nil : $0.doubleValue }
            let height = (params["height"] as? NSNumber).flatMap { CFGetTypeID($0) == CFBooleanGetTypeID() ? nil : $0.doubleValue }
            if width != nil || height != nil { options.onSizeChanged(width, height) }
        case "ui/notifications/request-teardown":
            guard !teardownRequested else { return }
            teardownRequested = true
            options.onRequestTeardown()
        default:
            break
        }
    }

    private func handleResponse(_ id: Any) {
        let key = "\(id)"
        finishTeardown(key)
    }

    // MARK: Host side

    /// The producing tool call: its input once the app initializes, and its result when it lands (only once, and never the input
    /// again, `host.ts:436-447`).
    func setToolCall(arguments: Any?, result: [String: Any]?) {
        if toolCall == nil || !toolCallSent {
            if toolCall?.result == nil { toolCall = (arguments, result) }
            sendToolCall()
            return
        }
        guard toolCall?.result == nil, let result else { return }
        toolCall = (toolCall?.arguments, result)
        notify("ui/notifications/tool-result", Self.normalizedToolResult(result))
    }

    /// Sends the context keys that changed since the app last saw them (never before it initialized).
    func updateHostContext() {
        guard initialized, let sent = sentContext else { return }
        let next = options.hostContext()
        var changes: [String: Any] = [:]
        for (key, value) in next where !Self.jsonEqual(value, sent[key]) {
            changes[key] = value
        }
        sentContext = next
        if !changes.isEmpty { notify("ui/notifications/host-context-changed", changes) }
    }

    func recordSentContext(_ context: [String: Any]) {
        sentContext = context
    }

    /// Asks the app to wrap up (`ui/resource-teardown`) and returns once it answers or after the timeout; then the host is
    /// disposed. Before initialization the app has nothing to save, so it ends at once. A second call while one runs waits for
    /// the same request.
    func teardown() async {
        guard !disposed, initialized else {
            disposed = true
            return
        }
        if teardownID != nil {
            await withCheckedContinuation { teardownWaiters.append($0) }
            return
        }
        let id = "goat-host-\(nextHostRequestID)"
        nextHostRequestID += 1
        teardownID = id
        let timeout = options.teardownTimeout
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            teardownWaiters.append(continuation)
            post(["jsonrpc": "2.0", "id": id, "method": "ui/resource-teardown", "params": [String: Any]()])
            Task { @MainActor in
                try? await Task.sleep(for: timeout)
                self.finishTeardown(id)
            }
        }
    }

    private func finishTeardown(_ id: String) {
        guard teardownID == id else { return }
        teardownID = nil
        disposed = true
        let waiters = teardownWaiters
        teardownWaiters.removeAll()
        for waiter in waiters { waiter.resume() }
    }

    func dispose() {
        disposed = true
        // A document that goes away stops what it still runs (independent review P2-9).
        for task in requestTasks.values { task.cancel() }
    }

    /// An unmount cannot wait for the response, but the app still gets the request before its view goes away.
    func teardownWithoutWaiting() {
        guard !disposed else { return }
        if initialized, teardownID == nil {
            let id = "goat-host-\(nextHostRequestID)"
            nextHostRequestID += 1
            post(["jsonrpc": "2.0", "id": id, "method": "ui/resource-teardown", "params": [String: Any]()])
        }
        dispose()
    }

    static func jsonEqual(_ left: Any?, _ right: Any?) -> Bool {
        func encode(_ value: Any?) -> Data? {
            guard let value else { return nil }
            return try? JSONSerialization.data(withJSONObject: value, options: [.fragmentsAllowed, .sortedKeys])
        }
        return encode(left) == encode(right)
    }
}
