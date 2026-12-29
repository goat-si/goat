import Foundation
#if canImport(Darwin)
import Darwin
#elseif canImport(Glibc)
import Glibc
#endif
#if canImport(UIKit) && !os(watchOS)
import UIKit
#endif

/// Thread-safe broker delivering live `HostFrame::BoardUpdate` (`type: "board_update"`) frames
/// to `LiveThreadBoardService`, scoped by `environmentID` with exact board-to-host ownership tracking.
final class LiveBoardEventBroker: @unchecked Sendable {
    struct BoardRoute: Sendable, Equatable {
        let transportEnvironmentID: String
        let logicalEnvironmentID: String
        let remoteMachine: RemoteMachineWireTarget?
    }

    private let lock = NSLock()
    private var environmentIDByBoardID: [String: String] = [:]
    private var boardRouteByBoardID: [String: BoardRoute] = [:]
    private var boardIDByThreadKey: [String: String] = [:]
    private var snapshotByEnvBoardKey: [String: ThreadBoardSnapshot] = [:]
    private var subscribersByEnvBoardKey: [String: [UUID: AsyncStream<ThreadBoardLiveUpdate>.Continuation]] = [:]

    private static func envBoardKey(environmentID: String, boardID: String) -> String {
        "\(environmentID)::\(boardID)"
    }

    func recordBoardMapping(
        environmentID: String,
        boardID: String,
        rawThreadID: String?,
        logicalEnvironmentID: String? = nil,
        remoteMachine: RemoteMachineWireTarget? = nil
    ) {
        guard !environmentID.isEmpty, !boardID.isEmpty else { return }
        let logicalEnv = (logicalEnvironmentID?.isEmpty == false ? logicalEnvironmentID! : nil)
            ?? remoteMachine?.nodeID
            ?? environmentID
        lock.withLock {
            environmentIDByBoardID[boardID] = environmentID
            boardRouteByBoardID[boardID] = BoardRoute(
                transportEnvironmentID: environmentID,
                logicalEnvironmentID: logicalEnv,
                remoteMachine: remoteMachine
            )
            if let rawThreadID, !rawThreadID.isEmpty {
                boardIDByThreadKey["\(logicalEnv)::\(rawThreadID)"] = boardID
            }
        }
    }

    func environmentID(forBoardID boardID: String) -> String? {
        lock.withLock { environmentIDByBoardID[boardID] }
    }

    func boardRoute(forBoardID boardID: String) -> BoardRoute? {
        lock.withLock {
            if let route = boardRouteByBoardID[boardID] { return route }
            guard let envID = environmentIDByBoardID[boardID] else { return nil }
            return BoardRoute(transportEnvironmentID: envID, logicalEnvironmentID: envID, remoteMachine: nil)
        }
    }

    func cachedBoardID(environmentID: String, rawThreadID: String) -> String? {
        lock.withLock { boardIDByThreadKey["\(environmentID)::\(rawThreadID)"] }
    }

    func recordSnapshot(environmentID: String, snapshot: ThreadBoardSnapshot) {
        let key = Self.envBoardKey(environmentID: environmentID, boardID: snapshot.boardID)
        let targets: [AsyncStream<ThreadBoardLiveUpdate>.Continuation] = lock.withLock {
            environmentIDByBoardID[snapshot.boardID] = environmentID
            snapshotByEnvBoardKey[key] = snapshot
            return Array((subscribersByEnvBoardKey[key] ?? [:]).values)
        }
        for cont in targets {
            cont.yield(.snapshotReplaced(snapshot))
        }
    }

    func cachedSnapshot(environmentID: String, boardID: String) -> ThreadBoardSnapshot? {
        lock.withLock { snapshotByEnvBoardKey[Self.envBoardKey(environmentID: environmentID, boardID: boardID)] }
    }

    private var _onResyncNeeded: (@Sendable (_ environmentID: String, _ boardID: String) -> Void)?
    private var _onLastSubscriberRemoved: (@Sendable (_ environmentID: String, _ boardID: String) -> Void)?

    /// Thread-safe lifecycle hook registration guarded by `lock` (prevents unsynchronized closure races).
    func setLifecycleCallbacks(
        onResyncNeeded: (@Sendable (_ environmentID: String, _ boardID: String) -> Void)?,
        onLastSubscriberRemoved: (@Sendable (_ environmentID: String, _ boardID: String) -> Void)?
    ) {
        lock.withLock {
            _onResyncNeeded = onResyncNeeded
            _onLastSubscriberRemoved = onLastSubscriberRemoved
        }
    }

    /// Handles `HostFrame::BoardUpdate` from raw JSON via Rust `LANE-RS-9` `wire_project_board_update_json`.
    func recordBoardUpdate(environmentID: String, rawJSON: String) {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return }
        recordBoardUpdate(environmentID: environmentID, root: root, rawJSON: rawJSON)
    }

    /// Handles `HostFrame::BoardUpdate` (`{ type: "board_update", boardId, update: { type: ... }, machine? }`)
    /// delegating projection to `MobileWireBoardProjector.projectBoardUpdate` (`LANE-RS-9`).
    func recordBoardUpdate(environmentID: String, root: [String: Any], rawJSON: String? = nil) {
        let boardIDHint = (root["boardId"] as? String) ?? ""
        let effectiveMembers: [String: ThreadBoardMember] = lock.withLock {
            let effectiveEnv = environmentIDByBoardID[boardIDHint] ?? environmentID
            let snap = snapshotByEnvBoardKey[Self.envBoardKey(environmentID: effectiveEnv, boardID: boardIDHint)]
            return Dictionary((snap?.members ?? []).map { ($0.id, $0) }, uniquingKeysWith: { _, latest in latest })
        }
        let encodedJSON = rawJSON ?? LiveGoatCoreClientProjections.encodeJSON(root)
        guard let projected = MobileWireBoardProjector.projectBoardUpdate(
            rawJSON: encodedJSON,
            membersByID: effectiveMembers
        ) else {
            return
        }
        let boardID = projected.boardID
        let (emitted, targets, resyncTarget, resyncCallback): (
            [ThreadBoardLiveUpdate],
            [AsyncStream<ThreadBoardLiveUpdate>.Continuation],
            (String, String)?,
            (@Sendable (String, String) -> Void)?
        ) = lock.withLock {
            let effectiveEnvID = environmentIDByBoardID[boardID] ?? environmentID
            let key = Self.envBoardKey(environmentID: effectiveEnvID, boardID: boardID)
            environmentIDByBoardID[boardID] = effectiveEnvID
            let subs = Array((subscribersByEnvBoardKey[key] ?? [:]).values)
            let current = snapshotByEnvBoardKey[key]
            var updates: [ThreadBoardLiveUpdate] = []
            var triggerResync: (String, String)?

            switch projected.update {
            case .event(let post):
                if let snap = current {
                    var posts = snap.posts
                    if let idx = posts.firstIndex(where: { $0.id == post.id }) {
                        posts[idx] = post
                    } else {
                        posts.append(post)
                    }
                    snapshotByEnvBoardKey[key] = snap.with(posts: posts, highWaterSeq: max(snap.highWaterSeq, post.seq))
                }
                updates.append(.postUpserted(post))
            case .plan(let goal, let outcomes):
                if let snap = current {
                    let updatedSnap = snap.with(goal: .some(goal), outcomes: outcomes)
                    snapshotByEnvBoardKey[key] = updatedSnap
                    updates.append(.snapshotReplaced(updatedSnap))
                }
            case .summary(let ownerThreadID, let newTitle, let hw):
                if let ownerThreadID, !ownerThreadID.isEmpty {
                    let logicalEnvID = boardRouteByBoardID[boardID]?.logicalEnvironmentID ?? effectiveEnvID
                    boardIDByThreadKey["\(logicalEnvID)::\(ownerThreadID)"] = boardID
                }
                if let snap = current {
                    let updatedSnap = snap.with(title: newTitle ?? snap.title, highWaterSeq: max(snap.highWaterSeq, hw))
                    snapshotByEnvBoardKey[key] = updatedSnap
                    updates.append(.snapshotReplaced(updatedSnap))
                }
            case .channels(let names):
                if let snap = current, !names.isEmpty {
                    let updatedSnap = snap.with(channels: names)
                    snapshotByEnvBoardKey[key] = updatedSnap
                    updates.append(.snapshotReplaced(updatedSnap))
                }
            case .member(let member):
                if let snap = current {
                    var members = snap.members
                    if let idx = members.firstIndex(where: { $0.id == member.id }) {
                        members[idx] = member
                    } else {
                        members.append(member)
                    }
                    let updatedSnap = snap.with(members: members)
                    snapshotByEnvBoardKey[key] = updatedSnap
                    updates.append(.snapshotReplaced(updatedSnap))
                }
            case .receipt(let eventID, let isResolved):
                if isResolved, let snap = current, let idx = snap.posts.firstIndex(where: { $0.id == eventID }) {
                    var posts = snap.posts
                    let resolved = posts[idx].resolving()
                    posts[idx] = resolved
                    snapshotByEnvBoardKey[key] = snap.with(posts: posts)
                    updates.append(.postUpserted(resolved))
                }
            case .resync(_, let requiresReload):
                if requiresReload {
                    triggerResync = (effectiveEnvID, boardID)
                }
            }
            return (updates, subs, triggerResync, triggerResync != nil ? _onResyncNeeded : nil)
        }
        for updateItem in emitted {
            for cont in targets { cont.yield(updateItem) }
        }
        if let (resyncEnv, resyncBoard) = resyncTarget {
            resyncCallback?(resyncEnv, resyncBoard)
        }
    }

    func subscribe(environmentID: String, boardID: String) -> AsyncStream<ThreadBoardLiveUpdate> {
        let token = UUID()
        let key = Self.envBoardKey(environmentID: environmentID, boardID: boardID)
        return AsyncStream(bufferingPolicy: .bufferingNewest(64)) { continuation in
            let initial: ThreadBoardSnapshot? = self.lock.withLock {
                var map = self.subscribersByEnvBoardKey[key] ?? [:]
                map[token] = continuation
                self.subscribersByEnvBoardKey[key] = map
                return self.snapshotByEnvBoardKey[key]
            }
            if let initial {
                continuation.yield(.snapshotReplaced(initial))
            }
            continuation.onTermination = { [weak self] _ in
                self?.unsubscribe(environmentID: environmentID, boardID: boardID, key: key, token: token)
            }
        }
    }

    private func unsubscribe(environmentID: String, boardID: String, key: String, token: UUID) {
        let removedCallback: (@Sendable (String, String) -> Void)? = lock.withLock {
            subscribersByEnvBoardKey[key]?.removeValue(forKey: token)
            if subscribersByEnvBoardKey[key]?.isEmpty == true {
                subscribersByEnvBoardKey.removeValue(forKey: key)
                return _onLastSubscriberRemoved
            }
            return nil
        }
        removedCallback?(environmentID, boardID)
    }

    func clearEnvironment(_ environmentID: String) {
        let prefix = "\(environmentID)::"
        let targets: [AsyncStream<ThreadBoardLiveUpdate>.Continuation] = lock.withLock {
            var finished: [AsyncStream<ThreadBoardLiveUpdate>.Continuation] = []
            for key in Array(subscribersByEnvBoardKey.keys) where key.hasPrefix(prefix) {
                if let map = subscribersByEnvBoardKey.removeValue(forKey: key) {
                    finished.append(contentsOf: map.values)
                }
            }
            for key in Array(snapshotByEnvBoardKey.keys) where key.hasPrefix(prefix) {
                snapshotByEnvBoardKey.removeValue(forKey: key)
            }
            let removedBoards = Set(environmentIDByBoardID.compactMap { $0.value == environmentID ? $0.key : nil })
            for key in Array(boardIDByThreadKey.keys) where key.hasPrefix(prefix) || removedBoards.contains(boardIDByThreadKey[key] ?? "") {
                boardIDByThreadKey.removeValue(forKey: key)
            }
            environmentIDByBoardID = environmentIDByBoardID.filter { $0.value != environmentID }
            boardRouteByBoardID = boardRouteByBoardID.filter { $0.value.transportEnvironmentID != environmentID }
            return finished
        }
        for cont in targets {
            cont.finish()
        }
    }
}

/// Thread-safe broker delivering live `HostFrame::GitActionProgress` (`event: GitActionProgressEvent`)
/// frames during `git_run_action`, correlated strictly by `(environmentID, cwd)` (never broadcasting
/// across unrelated threads on the same host).
final class LiveGitProgressBroker: @unchecked Sendable {
    private let lock = NSLock()
    private var handlersByEnvCwd: [String: [UUID: @Sendable (ThreadGitActionProgressEvent) -> Void]] = [:]

    private static func cwdKey(environmentID: String, cwd: String) -> String {
        let normalized = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        let stripped = normalized.count > 1 && normalized.hasSuffix("/") ? String(normalized.dropLast()) : normalized
        return "\(environmentID)::\(stripped)"
    }

    func register(
        environmentID: String,
        cwd: String,
        handler: @escaping @Sendable (ThreadGitActionProgressEvent) -> Void
    ) -> UUID {
        let token = UUID()
        let key = Self.cwdKey(environmentID: environmentID, cwd: cwd)
        lock.withLock {
            var map = handlersByEnvCwd[key] ?? [:]
            map[token] = handler
            handlersByEnvCwd[key] = map
        }
        return token
    }

    func unregister(environmentID: String, cwd: String, token: UUID) {
        let key = Self.cwdKey(environmentID: environmentID, cwd: cwd)
        lock.withLock {
            handlersByEnvCwd[key]?.removeValue(forKey: token)
            if handlersByEnvCwd[key]?.isEmpty == true {
                handlersByEnvCwd.removeValue(forKey: key)
            }
        }
    }

    func clearEnvironment(_ environmentID: String) {
        let prefix = "\(environmentID)::"
        lock.withLock {
            for key in Array(handlersByEnvCwd.keys) where key.hasPrefix(prefix) {
                handlersByEnvCwd.removeValue(forKey: key)
            }
        }
    }

    func publish(environmentID: String, root: [String: Any]) {
        guard let cwd = root["cwd"] as? String, !cwd.isEmpty else { return }
        let key = Self.cwdKey(environmentID: environmentID, cwd: cwd)
        let handlers: [@Sendable (ThreadGitActionProgressEvent) -> Void] = lock.withLock {
            Array((handlersByEnvCwd[key] ?? [:]).values)
        }
        guard !handlers.isEmpty else { return }
        // `HostFrame::GitActionProgress` nests `GitActionProgressEvent` inside `root["event"]`.
        let eventObj = (root["event"] as? [String: Any]) ?? root
        let kind = ((eventObj["kind"] as? String) ?? "").lowercased()
        let event: ThreadGitActionProgressEvent?
        switch kind {
        case "action_started":
            let phases = (eventObj["phases"] as? [String]) ?? []
            let firstLabel = phases.first.map { $0.capitalized } ?? GoatL10n.sourceText("Starting…")
            event = .phaseStarted(label: firstLabel)
        case "phase_started":
            let label = (eventObj["label"] as? String) ?? (eventObj["phase"] as? String) ?? GoatL10n.sourceText("Working…")
            event = .phaseStarted(label: label)
        case "hook_started":
            let name = (eventObj["hookName"] as? String) ?? (eventObj["hook"] as? String) ?? "hook"
            event = .hookStarted(hookName: name)
        case "hook_output":
            let text = (eventObj["text"] as? String) ?? (eventObj["chunk"] as? String) ?? ""
            event = text.isEmpty ? nil : .hookOutput(text: text)
        case "hook_finished":
            event = .hookFinished
        default:
            event = nil
        }
        if let event {
            for handler in handlers { handler(event) }
        }
    }
}

/// Ephemeral IPv4 loopback-only (`127.0.0.1:0`) HTTP server for serving Pen-fetched MCP app HTML
/// documents to `WKWebView` via `http://127.0.0.1:<port>/mcp-app/<token>/<filename>`, satisfying
/// `ThreadMcpAppDocument.acceptsAsset` without ever writing HTML to disk or exposing a LAN socket.
///
/// iOS takes the sockets of a suspended app, so the listener closes in the background and opens again when it is needed, on the
/// same port when that is still free. Addresses on screen then keep working.
final class LiveLoopbackAssetServer: @unchecked Sendable {
    static let shared: LiveLoopbackAssetServer = {
        let server = LiveLoopbackAssetServer()
        #if canImport(UIKit) && !os(watchOS)
        // Before the first window is active: a web view that iOS ended in the background asks for its page again at once.
        _ = NotificationCenter.default.addObserver(forName: UIApplication.willEnterForegroundNotification, object: nil, queue: nil) { [weak server] _ in
            server?.resume()
        }
        #endif
        return server
    }()
    private static let pathPrefix = "/mcp-app/"

    private struct Entry {
        let environmentID: String
        let data: Data
        let contentType: String
        let expiresAt: Date
    }

    private let lock = NSLock()
    private let queue = DispatchQueue(label: "si.goat.native.loopback-asset-server", qos: .userInitiated, attributes: .concurrent)
    private var listenerFD: Int32 = -1
    private var port: UInt16 = 0
    /// The port of the last listener, which the addresses handed out so far name.
    private var lastPort: UInt16 = 0
    private var isSuspended = false
    private var openedAt = ContinuousClock.now
    /// A listener that failed sooner than this is opened again only when it is needed, so a failure cannot repeat in a loop.
    var steadyAfter: Duration = .seconds(1)
    private var entriesByPath: [String: Entry] = [:]
    /// 0 while nothing listens.
    var openPortForTesting: Int { lock.withLock { Int(port) } }

    func register(
        environmentID: String,
        data: Data,
        contentType: String,
        filename: String,
        expiresAt: Date
    ) throws -> URL {
        let boundPort = try lock.withLock { try ensureStartedLocked() }
        let token = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
        let safeFile = filename
            .components(separatedBy: CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "._-")).inverted)
            .joined()
        let resolvedFile = safeFile.isEmpty ? "app.html" : safeFile
        let path = "\(Self.pathPrefix)\(token)/\(resolvedFile)"
        let now = Date()
        lock.withLock {
            entriesByPath = entriesByPath.filter { $0.value.expiresAt > now }
            entriesByPath[path] = Entry(
                environmentID: environmentID,
                data: data,
                contentType: contentType,
                expiresAt: expiresAt
            )
        }
        guard let url = URL(string: "http://127.0.0.1:\(boundPort)\(path)") else {
            throw GoatCoreError.mcpAppRefused(reason: "asset-url-invalid")
        }
        return url
    }

    func clearEnvironment(_ environmentID: String) {
        lock.withLock {
            entriesByPath = entriesByPath.filter { $0.value.environmentID != environmentID }
        }
    }

    func trimExpired(now: Date = Date()) -> (entries: UInt64, bytes: UInt64) {
        lock.withLock {
            var evictedEntries: UInt64 = 0
            var evictedBytes: UInt64 = 0
            // Some iOS 27.2 betas lack Foundation's Date <= and >=, and calling one crashes. < and > are safe.
            for (path, entry) in entriesByPath where !(now < entry.expiresAt) {
                evictedEntries &+= 1
                evictedBytes &+= UInt64(entry.data.count)
                entriesByPath.removeValue(forKey: path)
            }
            return (evictedEntries, evictedBytes)
        }
    }

    // MARK: - Listener

    /// Closes the listener before iOS suspends the app. Pages that are being sent finish.
    func suspend() {
        let retired: UInt16? = lock.withLock {
            isSuspended = true
            guard listenerFD >= 0 else { return nil }
            defer { listenerFD = -1; port = 0 }
            return port
        }
        // The accept loop owns the descriptor and closes it. A connection wakes it, as Darwin has no other safe way.
        if let retired { queue.async { Self.connectOnce(to: retired) } }
    }

    /// The app is in front again. Pages that are still valid can be asked for at any moment, without a new registration.
    func resume(now: Date = Date()) {
        lock.withLock { isSuspended = false }
        openIfPagesRemain(now: now)
    }

    private func openIfPagesRemain(now: Date = Date()) {
        lock.withLock {
            if !isSuspended, entriesByPath.values.contains(where: { $0.expiresAt > now }) { _ = try? ensureStartedLocked() }
        }
    }

    /// Where the page at `url` is served now: the same address, or the one on the new port when the listener had to move.
    /// Nil when the page is gone. Addresses of other servers come back as they are.
    func currentURL(for url: URL, now: Date = Date()) -> URL? {
        guard url.scheme == "http", url.host == "127.0.0.1", url.path.hasPrefix(Self.pathPrefix) else { return url }
        return lock.withLock {
            guard !isSuspended else { return url }
            guard let entry = entriesByPath[url.path], entry.expiresAt > now else { return nil }
            guard let current = try? ensureStartedLocked(), url.port != Int(current),
                  var moved = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return url }
            moved.port = Int(current)
            return moved.url
        }
    }

    /// Must be called while holding `lock`.
    private func ensureStartedLocked() throws -> UInt16 {
        if listenerFD >= 0, port > 0 { return port }
        let listener: (fd: Int32, port: UInt16)
        if lastPort > 0, let same = try? Self.openListener(on: lastPort) { listener = same } else { listener = try Self.openListener(on: 0) }
        listenerFD = listener.fd
        port = listener.port
        lastPort = listener.port
        openedAt = .now
        queue.async { [weak self] in
            self?.acceptLoop(listenFD: listener.fd)
        }
        return listener.port
    }

    private static func streamSocket() -> Int32 {
        #if canImport(Darwin)
        return Darwin.socket(AF_INET, SOCK_STREAM, 0)
        #else
        return Glibc.socket(AF_INET, Int32(SOCK_STREAM.rawValue), 0)
        #endif
    }

    private static func loopbackAddress(port: UInt16) -> sockaddr_in {
        var addr = sockaddr_in()
        #if canImport(Darwin)
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        #endif
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = port.bigEndian
        addr.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))
        return addr
    }

    /// Port 0 takes any free one.
    private static func openListener(on requested: UInt16) throws -> (fd: Int32, port: UInt16) {
        let fd = streamSocket()
        guard fd >= 0 else { throw GoatCoreError.mcpAppRefused(reason: "loopback-socket-failed") }
        var yes: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, socklen_t(MemoryLayout<Int32>.size))
        var addr = loopbackAddress(port: requested)
        let bindRes = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        guard bindRes == 0, listen(fd, 16) == 0 else {
            close(fd)
            throw GoatCoreError.mcpAppRefused(reason: "loopback-bind-failed")
        }
        var boundAddr = sockaddr_in()
        var boundLen = socklen_t(MemoryLayout<sockaddr_in>.size)
        let nameRes = withUnsafeMutablePointer(to: &boundAddr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                getsockname(fd, $0, &boundLen)
            }
        }
        guard nameRes == 0 else {
            close(fd)
            throw GoatCoreError.mcpAppRefused(reason: "loopback-port-failed")
        }
        return (fd, UInt16(bigEndian: boundAddr.sin_port))
    }

    private static func connectOnce(to port: UInt16) {
        let fd = streamSocket()
        guard fd >= 0 else { return }
        defer { close(fd) }
        var addr = loopbackAddress(port: port)
        _ = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
    }

    /// Runs until the listener is retired or `accept` fails, which it does for good once iOS took the socket.
    private func acceptLoop(listenFD: Int32) {
        while true {
            var clientAddr = sockaddr_in()
            var clientLen = socklen_t(MemoryLayout<sockaddr_in>.size)
            let clientFD = withUnsafeMutablePointer(to: &clientAddr) { ptr in
                ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                    accept(listenFD, $0, &clientLen)
                }
            }
            if clientFD < 0 {
                if errno == EINTR { continue }
                break
            }
            guard lock.withLock({ listenerFD == listenFD }) else {
                close(clientFD)
                break
            }
            queue.async { [weak self] in
                self?.handleClient(fd: clientFD)
            }
        }
        // Forgotten before it is closed, so a new listener never shares its number with a dead one.
        let failedWhileInUse = lock.withLock { () -> Bool in
            guard listenerFD == listenFD else { return false }
            listenerFD = -1
            port = 0
            return !isSuspended && steadyAfter < openedAt.duration(to: .now)
        }
        close(listenFD)
        // iOS took a listener that was opened in the background, and the app is in front: pages on screen need a new one.
        if failedWhileInUse { openIfPagesRemain() }
    }

    private func handleClient(fd: Int32) {
        defer { close(fd) }
        #if canImport(Darwin)
        var noSigPipe: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe, socklen_t(MemoryLayout<Int32>.size))
        #endif
        var timeout = timeval(tv_sec: 5, tv_usec: 0)
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
        var buffer = [UInt8](repeating: 0, count: 4096)
        let readCount = recv(fd, &buffer, buffer.count, 0)
        guard readCount > 0,
              let requestText = String(bytes: buffer[0..<readCount], encoding: .utf8),
              let firstLine = requestText.split(separator: "\r\n", maxSplits: 1).first else {
            return
        }
        let parts = firstLine.split(separator: " ")
        guard parts.count >= 2 else { return }
        let method = String(parts[0]).uppercased()
        let rawTarget = String(parts[1])
        let pathOnly = String(rawTarget.split(separator: "?", maxSplits: 1).first ?? "")

        guard method == "GET" || method == "HEAD" else {
            writeResponse(fd: fd, status: "405 Method Not Allowed", contentType: "text/plain", body: Data(), includeBody: false)
            return
        }
        let now = Date()
        let entry: Entry? = lock.withLock {
            guard let found = entriesByPath[pathOnly], found.expiresAt > now else { return nil }
            return found
        }
        guard let entry else {
            writeResponse(fd: fd, status: "404 Not Found", contentType: "text/plain", body: Data("Not Found".utf8), includeBody: method == "GET")
            return
        }
        writeResponse(
            fd: fd,
            status: "200 OK",
            contentType: entry.contentType,
            body: entry.data,
            includeBody: method == "GET"
        )
    }

    private func writeResponse(fd: Int32, status: String, contentType: String, body: Data, includeBody: Bool) {
        let header = "HTTP/1.1 \(status)\r\nContent-Type: \(contentType)\r\nContent-Length: \(body.count)\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n"
        var payload = Data(header.utf8)
        if includeBody {
            payload.append(body)
        }
        payload.withUnsafeBytes { rawBuf in
            guard let base = rawBuf.baseAddress else { return }
            var totalSent = 0
            while totalSent < payload.count {
                let sent = send(fd, base.advanced(by: totalSent), payload.count - totalSent, 0)
                if sent <= 0 { break }
                totalSent += sent
            }
        }
    }
}
