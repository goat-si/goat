import Foundation

public extension Notification.Name {
    /// Main queue. The object is the environment ID whose Memory eligibility changed.
    static let goatLiveMemoryAccessDidChange = Notification.Name("si.goat.native.liveMemoryAccessDidChange")
}

/// A hello belongs to exactly one transport attachment. A new hello also invalidates
/// in-flight work on the same socket (e.g. a changed grant).
struct LiveMemorySession: Equatable, Sendable {
    let generation = UUID()
    let environmentID: String
    let socketID: String
    let capabilities: [String]
    let scopes: Set<String>

    var readable: Bool { capabilities.contains(goat2PhoneCapabilityHostMemory) && scopes.contains("memory:read") }
    var settingsAccess: String {
        guard capabilities.contains("host_memory_settings") else { return "outdated" }
        return scopes.contains("settings:write") ? "writable" : "no_permission"
    }
}

/// The host identifies each subscription by subId. Never deliver a frame to another
/// attachment, or use a forwarded machine's settings or providers for this phone.
final class LiveMemoryStore: @unchecked Sendable {
    private struct Observer {
        let session: LiveMemorySession
        let type: String
        let receive: @Sendable ([String: Any]) -> Void
        let fail: @Sendable (any Error) -> Void
        var deadline: Task<Void, Never>?
    }

    private let lock = NSLock()
    private var sessions: [String: LiveMemorySession] = [:]
    private var observers: [String: Observer] = [:]

    func session(_ id: String, socketID: String) -> LiveMemorySession? {
        lock.withLock {
            guard let session = sessions[id], session.socketID == socketID else { return nil }
            return session
        }
    }

    func clear(_ id: String, socketID: String? = nil, replacingWith next: LiveMemorySession? = nil) {
        let expired = lock.withLock { () -> [Observer]? in
            if let socketID, !socketID.isEmpty, sessions[id]?.socketID != socketID { return nil }
            guard next != nil || sessions[id] != nil else { return nil }
            sessions[id] = next
            let ids = observers.compactMap { $0.value.session.environmentID == id ? $0.key : nil }
            return ids.compactMap { observers.removeValue(forKey: $0) }
        }
        guard let expired else { return }
        for observer in expired {
            observer.deadline?.cancel()
            observer.fail(GoatCoreError.environmentOffline(environmentID: id))
        }
        if next == nil { notifyAccessChanged(id) }
    }

    func notifyAccessChanged(_ id: String) {
        DispatchQueue.main.async {
            NotificationCenter.default.post(name: .goatLiveMemoryAccessDidChange, object: id)
        }
    }

    func handle(_ type: String, root: [String: Any], environmentID: String, socketID: String) {
        guard root["machine"] == nil || root["machine"] is NSNull else { return }
        if type == "phone_hello" {
            let hello = root["hello"] as? [String: Any]
            let capabilities = (hello?["capabilities"] ?? root["capabilities"]) as? [String] ?? []
            // Legacy phone scopes do not include memory:read or memory:write.
            clear(environmentID, replacingWith: LiveMemorySession(
                environmentID: environmentID, socketID: socketID, capabilities: capabilities,
                scopes: Set(root["scopes"] as? [String] ?? [])
            ))
            return
        }
        guard let id = root["subId"] as? String, id.hasPrefix("memory-") else { return }
        let observer = lock.withLock { () -> Observer? in
            guard let current = observers[id], current.session.environmentID == environmentID,
                  current.session.socketID == socketID, type == current.type || type == "error" else { return nil }
            current.deadline?.cancel()
            observers[id]?.deadline = nil
            return current
        }
        if type == "error" {
            observer?.fail(GoatCoreError.rpcFailure(message: root["message"] as? String ?? GoatL10n.sourceText("Memory subscription failed.")))
        } else {
            observer?.receive(root)
        }
    }

    private func remove(_ id: String) {
        let observer = lock.withLock { observers.removeValue(forKey: id) }
        observer?.deadline?.cancel()
    }

    private func timeout(_ id: String) {
        let observer = lock.withLock { () -> Observer? in
            guard observers[id]?.deadline != nil else { return nil }
            return observers.removeValue(forKey: id)
        }
        observer?.fail(GoatCoreError.rpcFailure(message: GoatL10n.sourceText("The host did not respond to the memory subscription.")))
    }

    func subscribe<Value: Sendable>(
        _ session: LiveMemorySession, bridge: any NativeClientBridgeProtocol,
        topic: String, response: String, timeout: Duration = .seconds(10),
        decode: @escaping @Sendable ([String: Any]) throws -> Value
    ) throws -> AsyncThrowingStream<Value, any Error> {
        try Task.checkCancellation()
        let id = "memory-" + UUID().uuidString
        let (stream, continuation) = AsyncThrowingStream<Value, any Error>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let observer = Observer(session: session, type: response, receive: { frame in
            do { continuation.yield(try decode(frame)) }
            catch { continuation.finish(throwing: error) }
        }, fail: { continuation.finish(throwing: $0) })
        try lock.withLock {
            guard sessions[session.environmentID] == session else {
                throw GoatCoreError.environmentOffline(environmentID: session.environmentID)
            }
            observers[id] = observer
            observers[id]?.deadline = Task { [weak self] in
                do { try await Task.sleep(for: timeout) } catch { return }
                self?.timeout(id)
            }
        }
        do {
            try bridge.sendRawText(socketID: session.socketID, text: LiveGoatCoreClientProjections.encodeJSON([
                "type": topic, "subId": id,
            ]))
        } catch {
            remove(id)
            continuation.finish(throwing: error)
            throw error
        }
        continuation.onTermination = { [weak self] _ in
            self?.remove(id)
            try? bridge.sendRawText(socketID: session.socketID, text: LiveGoatCoreClientProjections.encodeJSON([
                "type": "unsubscribe", "subId": id,
            ]))
        }
        return stream
    }

    deinit {
        for observer in observers.values {
            observer.deadline?.cancel()
            observer.fail(CancellationError())
        }
    }
}
