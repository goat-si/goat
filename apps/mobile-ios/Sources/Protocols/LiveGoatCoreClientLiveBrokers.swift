import Foundation
#if canImport(Darwin)
import Darwin
#elseif canImport(Glibc)
import Glibc
#endif

/// Live peer machine record projected from `HostFrame::Fleet` / `fleet_summary` / `fleet_delta`
/// for Hub Nodes and Terminal Launcher.
struct LiveHubFleetNodeRecord: Sendable, Equatable {
    let nodeID: String
    let name: String
    let isOnline: Bool
    let isHub: Bool
    let transportSummary: String?
    let routesSummary: String?
    let lastSeenText: String?
    let classBadges: [String]
    let facts: [String]
    let missingCLIs: [String]
    let childOptIn: Bool?
    let removable: Bool
}

/// Live project script cached from `HostFrame::Projects`.
struct LiveProjectScriptRecord: Sendable, Equatable {
    let id: String
    let name: String
    let command: String
}

/// Live native subagent tracked from `thread_reset` / `thread_event` / `thread_event_batch`.
struct LiveNativeSubagentRecord: Sendable, Equatable {
    let subagentID: String
    let driver: String
    let runID: String
    let title: String
    let task: String
    let status: AgentStatus
    let updatedAt: Date
}

/// Live child thread card tracked from `cards_reset` / `card_changed` / `cards_changed`.
struct LiveChildThreadRecord: Sendable, Equatable {
    let rawThreadID: String
    let parentRawThreadID: String
    let title: String
    let activeRunID: String?
    let status: AgentStatus
    let updatedAt: Date
}

/// Live active background command/monitor/task item on a thread.
struct LiveBackgroundTaskRecord: Sendable, Equatable {
    let taskID: String
    let kind: ThreadBackgroundWork.Item.Kind
    let label: String
    let description: String?
    let waiting: Bool
}

/// Scoped terminal session ID helper preventing multi-machine (`t1`/`t2`) and Fleet remote
/// collisions while keeping raw host `terminalId` values on the wire (`P0-11`, `P1-14`).
enum LiveTerminalSessionID: Sendable {
    static let prefix = "goat2-term::"
    static let maxTerminalInputUTF16 = 65_536

    struct Components: Sendable, Equatable, Hashable {
        let environmentID: String
        let remoteNodeID: String?
        let rawTerminalID: String
    }

    static func encode(
        environmentID: String,
        remoteNodeID: String?,
        rawTerminalID: String
    ) -> String {
        let raw = rawTerminalIDValue(from: rawTerminalID)
        let scopeEnv = esc(environmentID)
        let scopeRemote = esc(remoteNodeID ?? "")
        let scopeTerm = esc(raw)
        return "\(prefix)\(scopeEnv)::\(scopeRemote)::\(scopeTerm)"
    }

    static func decode(_ value: String) -> Components? {
        guard value.hasPrefix(prefix) else { return nil }
        let rest = String(value.dropFirst(prefix.count))
        let parts = rest.components(separatedBy: "::")
        guard parts.count == 3,
              let env = unesc(parts[0]), !env.isEmpty,
              let remote = unesc(parts[1]),
              let term = unesc(parts[2]), !term.isEmpty else {
            return nil
        }
        return Components(
            environmentID: env,
            remoteNodeID: remote.isEmpty ? nil : remote,
            rawTerminalID: term
        )
    }

    static func rawTerminalIDValue(from value: String) -> String {
        decode(value)?.rawTerminalID ?? value
    }

    static func compositeKey(environmentID: String, remoteNodeID: String?, rawTerminalID: String) -> String {
        "\(environmentID)::\(remoteNodeID ?? "")::\(rawTerminalID)"
    }

    /// Splits large terminal pastes into bounded UTF-16 chunks (`<= 65,536` UTF-16 code units,
    /// `crates/goat2-contracts/src/limits.rs:251`) without splitting UTF-16 surrogate pairs or scalars.
    static func splitInputUTF16(_ input: String, maxUTF16Units: Int = maxTerminalInputUTF16) -> [String] {
        guard !input.isEmpty else { return [] }
        let limit = max(2, maxUTF16Units)
        if input.utf16.count <= limit {
            return [input]
        }
        var chunks: [String] = []
        var chunkStart = input.startIndex
        var currentUnits = 0
        var idx = input.startIndex
        while idx < input.endIndex {
            let next = input.index(after: idx)
            let charUnits = input[idx].utf16.count
            if currentUnits > 0 && currentUnits + charUnits > limit {
                chunks.append(String(input[chunkStart..<idx]))
                chunkStart = idx
                currentUnits = 0
            }
            if charUnits > limit {
                // Degenerate single extended grapheme cluster > limit: split on UnicodeScalar boundaries.
                var scalarStart = idx
                var scalarUnits = 0
                var sIdx = idx
                while sIdx < next {
                    let sNext = input.unicodeScalars.index(after: sIdx)
                    let sUnits = input.unicodeScalars[sIdx].utf16.count
                    if scalarUnits > 0 && scalarUnits + sUnits > limit {
                        chunks.append(String(input[scalarStart..<sIdx]))
                        scalarStart = sIdx
                        scalarUnits = 0
                    }
                    scalarUnits += sUnits
                    sIdx = sNext
                }
                if scalarStart < next {
                    chunks.append(String(input[scalarStart..<next]))
                }
                chunkStart = next
                currentUnits = 0
            } else {
                currentUnits += charUnits
            }
            idx = next
        }
        if chunkStart < input.endIndex {
            chunks.append(String(input[chunkStart..<input.endIndex]))
        }
        return chunks
    }

    private static let allowed = CharacterSet(
        charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.~"
    )

    private static func esc(_ s: String) -> String {
        s.addingPercentEncoding(withAllowedCharacters: allowed) ?? s
    }

    private static func unesc(_ s: String) -> String? {
        s.removingPercentEncoding
    }
}

/// Live terminal lifecycle & stream events projected from host `terminal_*` frames (`P0-13`, `P1-13`).
public enum LiveTerminalLifecycleEvent: Sendable, Equatable {
    case resized(cols: Int, rows: Int, leads: Bool?)
    case statusChanged(status: TerminalStatus, exitCode: Int?)
    case exited(reason: String, exitCode: Int?)
    case resumed(cursor: TerminalCursor, resumed: Bool)
    case transportDisconnected
    case transportReconnected
}

enum LiveTerminalStreamEvent: Sendable, Equatable {
    case output(data: Data, reset: Bool)
    case lifecycle(LiveTerminalLifecycleEvent)
}

enum LiveTerminalStreamDisconnectError: Error, Sendable, Equatable {
    case transportDisconnected
}

/// Composite-keyed terminal session entry holding both the projected `TerminalSessionItem`
/// and exact wire routing metadata (`transportEnvironmentID`, `remoteMachine`, `wireThreadID`, `rawTerminalID`).
struct LiveStoredTerminalSession: Sendable, Equatable {
    let transportEnvironmentID: String
    let remoteMachine: RemoteMachineWireTarget?
    let wireThreadID: String
    let fullThreadID: String
    let rawTerminalID: String
    var item: TerminalSessionItem

    var compositeKey: String {
        LiveTerminalSessionID.compositeKey(
            environmentID: transportEnvironmentID,
            remoteNodeID: remoteMachine?.nodeID,
            rawTerminalID: rawTerminalID
        )
    }
}

/// Thread-safe composite-keyed terminal session store (`P0-11`, `P0-14`, `P1-13`, `P1-14`).
/// Eliminates cross-machine `t1`/`t2` cache collisions while remaining compatible with both
/// raw and scoped `sessionID` lookups.
final class LiveTerminalSessionStore: @unchecked Sendable {
    private let lock = NSLock()
    private var sessionsByCompositeKey: [String: LiveStoredTerminalSession] = [:]

    func upsert(_ entry: LiveStoredTerminalSession) {
        lock.withLock {
            sessionsByCompositeKey[entry.compositeKey] = entry
        }
    }

    func upsertMany(_ entries: [LiveStoredTerminalSession]) {
        lock.withLock {
            for entry in entries {
                sessionsByCompositeKey[entry.compositeKey] = entry
            }
        }
    }

    func reconcile(
        transportEnvironmentID: String,
        remoteNodeID: String?,
        wireThreadID: String,
        entries: [LiveStoredTerminalSession]
    ) {
        lock.withLock {
            let incomingKeys = Set(entries.map(\.compositeKey))
            for (key, existing) in sessionsByCompositeKey
                where existing.transportEnvironmentID == transportEnvironmentID
                    && existing.remoteMachine?.nodeID == remoteNodeID
                    && existing.wireThreadID == wireThreadID
                    && !incomingKeys.contains(key) {
                sessionsByCompositeKey.removeValue(forKey: key)
            }
            for entry in entries {
                sessionsByCompositeKey[entry.compositeKey] = entry
            }
        }
    }

    func replace(oldCompositeKey: String, with entry: LiveStoredTerminalSession) {
        lock.withLock {
            sessionsByCompositeKey.removeValue(forKey: oldCompositeKey)
            sessionsByCompositeKey[entry.compositeKey] = entry
        }
    }

    func remove(compositeKey: String) {
        lock.withLock {
            _ = sessionsByCompositeKey.removeValue(forKey: compositeKey)
        }
    }

    func clearEnvironment(_ environmentID: String) {
        lock.withLock {
            sessionsByCompositeKey = sessionsByCompositeKey.filter {
                $0.value.transportEnvironmentID != environmentID
            }
        }
    }

    func clearAll() {
        lock.withLock {
            sessionsByCompositeKey.removeAll()
        }
    }

    func lookup(sessionID: String, preferredEnvironmentID: String? = nil) -> LiveStoredTerminalSession? {
        lock.withLock {
            if let decoded = LiveTerminalSessionID.decode(sessionID) {
                let key = LiveTerminalSessionID.compositeKey(
                    environmentID: decoded.environmentID,
                    remoteNodeID: decoded.remoteNodeID,
                    rawTerminalID: decoded.rawTerminalID
                )
                if let exact = sessionsByCompositeKey[key] {
                    return exact
                }
            }
            if let exactByItemID = sessionsByCompositeKey.values.first(where: { $0.item.sessionID == sessionID }) {
                return exactByItemID
            }
            let rawMatches = sessionsByCompositeKey.values.filter { $0.rawTerminalID == sessionID }
            if rawMatches.count == 1 {
                return rawMatches[0]
            }
            if let preferredEnvironmentID,
               let preferred = rawMatches.first(where: { $0.transportEnvironmentID == preferredEnvironmentID && $0.remoteMachine == nil })
                ?? rawMatches.first(where: { $0.transportEnvironmentID == preferredEnvironmentID }) {
                return preferred
            }
            return rawMatches.first
        }
    }

    func lookupByWire(
        transportEnvironmentID: String,
        remoteNodeID: String?,
        rawTerminalID: String
    ) -> LiveStoredTerminalSession? {
        lock.withLock {
            let exactKey = LiveTerminalSessionID.compositeKey(
                environmentID: transportEnvironmentID,
                remoteNodeID: remoteNodeID,
                rawTerminalID: rawTerminalID
            )
            if let exact = sessionsByCompositeKey[exactKey] {
                return exact
            }
            if remoteNodeID == nil {
                return sessionsByCompositeKey.values.first {
                    $0.transportEnvironmentID == transportEnvironmentID && $0.rawTerminalID == rawTerminalID
                }
            }
            return nil
        }
    }

    func allEntries() -> [LiveStoredTerminalSession] {
        lock.withLock { Array(sessionsByCompositeKey.values) }
    }

    func allItems() -> [TerminalSessionItem] {
        lock.withLock { sessionsByCompositeKey.values.map(\.item) }
    }

    func updateStatus(
        transportEnvironmentID: String,
        remoteNodeID: String?,
        rawTerminalID: String,
        status: TerminalStatus,
        exitCode: Int?
    ) -> LiveStoredTerminalSession? {
        lock.withLock {
            guard let existing = findLocked(
                transportEnvironmentID: transportEnvironmentID,
                remoteNodeID: remoteNodeID,
                rawTerminalID: rawTerminalID
            ) else { return nil }
            let resolvedExitCode: Int? = (status == .running || status == .starting || status == .reconnecting)
                ? nil
                : (exitCode ?? existing.item.exitCode)
            var updated = existing
            updated.item = TerminalSessionItem(
                sessionID: existing.item.sessionID,
                environmentID: existing.item.environmentID,
                threadID: existing.item.threadID,
                cwd: existing.item.cwd,
                status: status,
                exitCode: resolvedExitCode,
                dimensions: existing.item.dimensions,
                metadata: existing.item.metadata,
                reconnectGeneration: existing.item.reconnectGeneration,
                cursor: existing.item.cursor,
                outputLines: existing.item.outputLines
            )
            sessionsByCompositeKey[updated.compositeKey] = updated
            return updated
        }
    }

    func updateDimensions(
        transportEnvironmentID: String,
        remoteNodeID: String?,
        rawTerminalID: String,
        cols: Int,
        rows: Int
    ) -> LiveStoredTerminalSession? {
        lock.withLock {
            guard let existing = findLocked(
                transportEnvironmentID: transportEnvironmentID,
                remoteNodeID: remoteNodeID,
                rawTerminalID: rawTerminalID
            ) else { return nil }
            var updated = existing
            updated.item = TerminalSessionItem(
                sessionID: existing.item.sessionID,
                environmentID: existing.item.environmentID,
                threadID: existing.item.threadID,
                cwd: existing.item.cwd,
                status: existing.item.status,
                exitCode: existing.item.exitCode,
                dimensions: TerminalDimensions(cols: cols, rows: rows),
                metadata: existing.item.metadata,
                reconnectGeneration: existing.item.reconnectGeneration,
                cursor: existing.item.cursor,
                outputLines: existing.item.outputLines
            )
            sessionsByCompositeKey[updated.compositeKey] = updated
            return updated
        }
    }

    func updateCursor(
        transportEnvironmentID: String,
        remoteNodeID: String?,
        rawTerminalID: String,
        cursor: TerminalCursor
    ) -> LiveStoredTerminalSession? {
        lock.withLock {
            guard let existing = findLocked(
                transportEnvironmentID: transportEnvironmentID,
                remoteNodeID: remoteNodeID,
                rawTerminalID: rawTerminalID
            ) else { return nil }
            var updated = existing
            updated.item = TerminalSessionItem(
                sessionID: existing.item.sessionID,
                environmentID: existing.item.environmentID,
                threadID: existing.item.threadID,
                cwd: existing.item.cwd,
                status: existing.item.status,
                exitCode: existing.item.exitCode,
                dimensions: existing.item.dimensions,
                metadata: existing.item.metadata,
                reconnectGeneration: existing.item.reconnectGeneration,
                cursor: cursor,
                outputLines: existing.item.outputLines
            )
            sessionsByCompositeKey[updated.compositeKey] = updated
            return updated
        }
    }

    private func findLocked(
        transportEnvironmentID: String,
        remoteNodeID: String?,
        rawTerminalID: String
    ) -> LiveStoredTerminalSession? {
        let exactKey = LiveTerminalSessionID.compositeKey(
            environmentID: transportEnvironmentID,
            remoteNodeID: remoteNodeID,
            rawTerminalID: rawTerminalID
        )
        if let exact = sessionsByCompositeKey[exactKey] {
            return exact
        }
        if remoteNodeID == nil {
            return sessionsByCompositeKey.values.first {
                $0.transportEnvironmentID == transportEnvironmentID && $0.rawTerminalID == rawTerminalID
            }
        }
        return nil
    }
}

/// Thread-safe broker delivering live `terminal_output` / `terminal_exited` / `terminal_resized` /
/// `terminal_status` / `terminal_resume` frames scoped strictly by `subId` (with legacy fallback
/// when `subId` is absent), preserving empty `reset: true` clears and cursor positions across WS drops.
final class LiveTerminalOutputBroker: @unchecked Sendable {
    private enum Sink {
        case data(AsyncThrowingStream<Data, any Error>.Continuation)
        case event(AsyncThrowingStream<LiveTerminalStreamEvent, any Error>.Continuation)
    }

    private struct SubscriptionRecord {
        let subID: String
        let environmentID: String
        let remoteNodeID: String?
        let rawTerminalID: String
        let sink: Sink
        let onCancel: @Sendable () -> Void

        var compositeKey: String {
            LiveTerminalSessionID.compositeKey(
                environmentID: environmentID,
                remoteNodeID: remoteNodeID,
                rawTerminalID: rawTerminalID
            )
        }
    }

    private let lock = NSLock()
    private var subscriptionsBySubID: [String: SubscriptionRecord] = [:]
    private var cursorByCompositeKey: [String: TerminalCursor] = [:]

    func subscribe(
        environmentID: String,
        sessionID: String
    ) -> AsyncThrowingStream<Data, any Error> {
        let subID = "legacy-sub-\(UUID().uuidString)"
        return subscribeData(
            subID: subID,
            environmentID: environmentID,
            remoteNodeID: nil,
            rawTerminalID: sessionID,
            onCancel: {}
        )
    }

    func subscribeData(
        subID: String,
        environmentID: String,
        remoteNodeID: String?,
        rawTerminalID: String,
        onCancel: @escaping @Sendable () -> Void
    ) -> AsyncThrowingStream<Data, any Error> {
        AsyncThrowingStream(bufferingPolicy: .bufferingNewest(256)) { continuation in
            let record = SubscriptionRecord(
                subID: subID,
                environmentID: environmentID,
                remoteNodeID: remoteNodeID,
                rawTerminalID: rawTerminalID,
                sink: .data(continuation),
                onCancel: onCancel
            )
            self.lock.withLock {
                self.subscriptionsBySubID[subID] = record
            }
            continuation.onTermination = { [weak self] _ in
                self?.unsubscribe(subID: subID)
            }
        }
    }

    func subscribeEvents(
        subID: String,
        environmentID: String,
        remoteNodeID: String?,
        rawTerminalID: String,
        onCancel: @escaping @Sendable () -> Void
    ) -> AsyncThrowingStream<LiveTerminalStreamEvent, any Error> {
        AsyncThrowingStream(bufferingPolicy: .bufferingNewest(256)) { continuation in
            let record = SubscriptionRecord(
                subID: subID,
                environmentID: environmentID,
                remoteNodeID: remoteNodeID,
                rawTerminalID: rawTerminalID,
                sink: .event(continuation),
                onCancel: onCancel
            )
            self.lock.withLock {
                self.subscriptionsBySubID[subID] = record
            }
            continuation.onTermination = { [weak self] _ in
                self?.unsubscribe(subID: subID)
            }
        }
    }

    private func unsubscribe(subID: String) {
        let removed: SubscriptionRecord? = lock.withLock {
            subscriptionsBySubID.removeValue(forKey: subID)
        }
        removed?.onCancel()
    }

    func remoteNodeID(forSubID subID: String?) -> String? {
        guard let subID, !subID.isEmpty else { return nil }
        return lock.withLock { subscriptionsBySubID[subID]?.remoteNodeID }
    }

    func recordCursor(
        environmentID: String,
        remoteNodeID: String?,
        rawTerminalID: String,
        cursor: TerminalCursor
    ) {
        let key = LiveTerminalSessionID.compositeKey(
            environmentID: environmentID,
            remoteNodeID: remoteNodeID,
            rawTerminalID: rawTerminalID
        )
        lock.withLock {
            cursorByCompositeKey[key] = cursor
        }
    }

    func savedCursor(
        environmentID: String,
        remoteNodeID: String?,
        rawTerminalID: String
    ) -> TerminalCursor? {
        let key = LiveTerminalSessionID.compositeKey(
            environmentID: environmentID,
            remoteNodeID: remoteNodeID,
            rawTerminalID: rawTerminalID
        )
        return lock.withLock { cursorByCompositeKey[key] }
    }

    func forgetCursor(
        environmentID: String,
        remoteNodeID: String?,
        rawTerminalID: String
    ) {
        let key = LiveTerminalSessionID.compositeKey(
            environmentID: environmentID,
            remoteNodeID: remoteNodeID,
            rawTerminalID: rawTerminalID
        )
        lock.withLock {
            _ = cursorByCompositeKey.removeValue(forKey: key)
        }
    }

    func publishOutput(
        subID: String? = nil,
        environmentID: String,
        sessionID: String,
        data: Data,
        reset: Bool,
        gap: Bool = false,
        cursor: TerminalCursor? = nil
    ) {
        let shouldReset = reset || (gap && !data.isEmpty)
        guard shouldReset || !data.isEmpty else { return }
        let targets: [SubscriptionRecord] = lock.withLock {
            let matched = matchingLocked(subID: subID, environmentID: environmentID, rawTerminalID: sessionID)
            if let cursor {
                if matched.isEmpty {
                    let key = LiveTerminalSessionID.compositeKey(
                        environmentID: environmentID,
                        remoteNodeID: nil,
                        rawTerminalID: sessionID
                    )
                    cursorByCompositeKey[key] = cursor
                } else {
                    for sub in matched {
                        cursorByCompositeKey[sub.compositeKey] = cursor
                    }
                }
            }
            return matched
        }
        for target in targets {
            switch target.sink {
            case .data(let cont):
                if shouldReset {
                    // Empty reset (`terminal_clear`) yields a 0-byte reset marker; reset+replay yields
                    // the 0-byte reset marker followed by the replay bytes so nothing is ever dropped.
                    cont.yield(Data())
                    if !data.isEmpty {
                        cont.yield(data)
                    }
                } else {
                    cont.yield(data)
                }
            case .event(let cont):
                cont.yield(.output(data: data, reset: shouldReset))
            }
        }
    }

    func publishLifecycle(
        subID: String? = nil,
        environmentID: String,
        sessionID: String,
        event: LiveTerminalLifecycleEvent
    ) {
        let targets: [SubscriptionRecord] = lock.withLock {
            matchingLocked(subID: subID, environmentID: environmentID, rawTerminalID: sessionID)
        }
        for target in targets {
            if case .event(let cont) = target.sink {
                cont.yield(.lifecycle(event))
            }
        }
    }

    /// Removes a subscription without clearing its saved resume cursor (used when a reconnect
    /// `sendRawText` fails so the subsequent retry still resumes from the last delivered position).
    func cancelSubscriptionWithoutClearingCursor(subID: String) {
        let removed: SubscriptionRecord? = lock.withLock {
            subscriptionsBySubID.removeValue(forKey: subID)
        }
        guard let removed else { return }
        switch removed.sink {
        case .data(let cont): cont.finish()
        case .event(let cont): cont.finish()
        }
    }

    /// Surfaces a subscription-scoped `HostFrame::Error` (e.g. when `core_disconnected` permanently
    /// gives up) to the matching terminal subscriber and closes that subscription.
    func failSubscription(subID: String, environmentID: String, message: String) {
        let removed: SubscriptionRecord? = lock.withLock {
            guard let existing = subscriptionsBySubID[subID],
                  existing.environmentID == environmentID else {
                return nil
            }
            subscriptionsBySubID.removeValue(forKey: subID)
            cursorByCompositeKey.removeValue(forKey: existing.compositeKey)
            return existing
        }
        guard let removed else { return }
        let error = GoatCoreError.rpcFailure(message: message)
        switch removed.sink {
        case .data(let cont): cont.finish(throwing: error)
        case .event(let cont): cont.finish(throwing: error)
        }
    }

    func finishSession(subID: String? = nil, environmentID: String, sessionID: String) {
        let targets: [SubscriptionRecord] = lock.withLock {
            let matched = matchingLocked(subID: subID, environmentID: environmentID, rawTerminalID: sessionID)
            for sub in matched {
                subscriptionsBySubID.removeValue(forKey: sub.subID)
                cursorByCompositeKey.removeValue(forKey: sub.compositeKey)
            }
            // Only clear the local (`remoteNodeID: nil`) fallback cursor when `subID` is absent
            // so a remote peer's `t1` exit never clobbers a local machine's `t1` resume cursor.
            if subID == nil {
                let fallbackKey = LiveTerminalSessionID.compositeKey(
                    environmentID: environmentID,
                    remoteNodeID: nil,
                    rawTerminalID: sessionID
                )
                cursorByCompositeKey.removeValue(forKey: fallbackKey)
            }
            return matched
        }
        for target in targets {
            switch target.sink {
            case .data(let cont): cont.finish()
            case .event(let cont): cont.finish()
            }
        }
    }

    /// Socket dropped: fail active subscribers with a recoverable disconnect error while keeping
    /// saved cursors so `TerminalOutputSubscription` can resubscribe with `after: cursor` on reconnect.
    func clearEnvironment(_ environmentID: String) {
        let targets: [SubscriptionRecord] = lock.withLock {
            var removed: [SubscriptionRecord] = []
            for key in Array(subscriptionsBySubID.keys) {
                if subscriptionsBySubID[key]?.environmentID == environmentID,
                   let rec = subscriptionsBySubID.removeValue(forKey: key) {
                    removed.append(rec)
                }
            }
            return removed
        }
        for target in targets {
            switch target.sink {
            case .data(let cont):
                cont.finish()
            case .event(let cont):
                cont.yield(.lifecycle(.transportDisconnected))
                cont.finish(throwing: LiveTerminalStreamDisconnectError.transportDisconnected)
            }
        }
    }

    func finishAll() {
        let targets: [SubscriptionRecord] = lock.withLock {
            let all = Array(subscriptionsBySubID.values)
            subscriptionsBySubID.removeAll()
            cursorByCompositeKey.removeAll()
            return all
        }
        for target in targets {
            switch target.sink {
            case .data(let cont): cont.finish()
            case .event(let cont): cont.finish()
            }
        }
    }

    private func matchingLocked(
        subID: String?,
        environmentID: String,
        rawTerminalID: String
    ) -> [SubscriptionRecord] {
        if let subID, !subID.isEmpty {
            guard let exact = subscriptionsBySubID[subID],
                  exact.environmentID == environmentID else {
                return []
            }
            return [exact]
        }
        return subscriptionsBySubID.values.filter {
            $0.environmentID == environmentID && $0.rawTerminalID == rawTerminalID
        }
    }
}

/// Thread-safe broker delivering live `HostFrame::BoardUpdate` (`type: "board_update"`) frames
/// to `LiveThreadBoardService`, scoped by `environmentID` with exact board-to-host ownership tracking.
final class LiveBoardEventBroker: @unchecked Sendable {
    private let lock = NSLock()
    private var environmentIDByBoardID: [String: String] = [:]
    private var boardIDByThreadKey: [String: String] = [:]
    private var snapshotByEnvBoardKey: [String: ThreadBoardSnapshot] = [:]
    private var subscribersByEnvBoardKey: [String: [UUID: AsyncStream<ThreadBoardLiveUpdate>.Continuation]] = [:]

    private static func envBoardKey(environmentID: String, boardID: String) -> String {
        "\(environmentID)::\(boardID)"
    }

    func recordBoardMapping(environmentID: String, boardID: String, rawThreadID: String?) {
        guard !environmentID.isEmpty, !boardID.isEmpty else { return }
        lock.withLock {
            environmentIDByBoardID[boardID] = environmentID
            if let rawThreadID, !rawThreadID.isEmpty {
                boardIDByThreadKey["\(environmentID)::\(rawThreadID)"] = boardID
            }
        }
    }

    func environmentID(forBoardID boardID: String) -> String? {
        lock.withLock { environmentIDByBoardID[boardID] }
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

    /// Handles `HostFrame::BoardUpdate` (`{ type: "board_update", boardId, update: { type: ... }, machine? }`).
    func recordBoardUpdate(environmentID: String, root: [String: Any]) {
        guard let boardID = (root["boardId"] as? String), !boardID.isEmpty,
              let update = root["update"] as? [String: Any],
              let updateType = (update["type"] as? String)?.lowercased() else {
            return
        }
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

            switch updateType {
            case "event":
                if let eventObj = update["event"] as? [String: Any] {
                    let membersByID = Dictionary(uniqueKeysWithValues: (current?.members ?? []).map { ($0.id, $0) })
                    if let post = LiveThreadBoardService.parseBoardEvent(eventObj, membersByID: membersByID) {
                        if let snap = current {
                            var posts = snap.posts
                            if let idx = posts.firstIndex(where: { $0.id == post.id }) {
                                posts[idx] = post
                            } else {
                                posts.append(post)
                            }
                            let updatedSnap = ThreadBoardSnapshot(
                                boardID: snap.boardID,
                                threadID: snap.threadID,
                                title: snap.title,
                                goal: snap.goal,
                                outcomes: snap.outcomes,
                                members: snap.members,
                                posts: posts,
                                channels: snap.channels,
                                isReadOnly: snap.isReadOnly,
                                canResolve: snap.canResolve,
                                highWaterSeq: max(snap.highWaterSeq, post.seq)
                            )
                            snapshotByEnvBoardKey[key] = updatedSnap
                        }
                        updates.append(.postUpserted(post))
                    }
                }
            case "plan":
                if let planObj = update["plan"] as? [String: Any], let snap = current {
                    let parsed = LiveThreadBoardService.parseBoardPlan(planObj)
                    let updatedSnap = ThreadBoardSnapshot(
                        boardID: snap.boardID,
                        threadID: snap.threadID,
                        title: snap.title,
                        goal: parsed.goal,
                        outcomes: parsed.outcomes,
                        members: snap.members,
                        posts: snap.posts,
                        channels: snap.channels,
                        isReadOnly: snap.isReadOnly,
                        canResolve: snap.canResolve,
                        highWaterSeq: snap.highWaterSeq
                    )
                    snapshotByEnvBoardKey[key] = updatedSnap
                    updates.append(.snapshotReplaced(updatedSnap))
                }
            case "summary":
                if let summaryObj = update["summary"] as? [String: Any] {
                    if let ownerThread = summaryObj["ownerThreadId"] as? String, !ownerThread.isEmpty {
                        boardIDByThreadKey["\(effectiveEnvID)::\(ownerThread)"] = boardID
                    }
                    let hw = LiveGoatCoreClientProjections.uint64Value(summaryObj["highWater"]).map(Int.init) ?? 0
                    if let snap = current {
                        let newTitle = (summaryObj["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? snap.title
                        let updatedSnap = ThreadBoardSnapshot(
                            boardID: snap.boardID,
                            threadID: snap.threadID,
                            title: newTitle,
                            goal: snap.goal,
                            outcomes: snap.outcomes,
                            members: snap.members,
                            posts: snap.posts,
                            channels: snap.channels,
                            isReadOnly: snap.isReadOnly,
                            canResolve: snap.canResolve,
                            highWaterSeq: max(snap.highWaterSeq, hw)
                        )
                        snapshotByEnvBoardKey[key] = updatedSnap
                        updates.append(.snapshotReplaced(updatedSnap))
                    }
                }
            case "channels":
                if let rawChannels = update["channels"] as? [[String: Any]] {
                    let names = rawChannels.compactMap { $0["name"] as? String }.filter { !$0.isEmpty }
                    if let snap = current, !names.isEmpty {
                        let updatedSnap = ThreadBoardSnapshot(
                            boardID: snap.boardID,
                            threadID: snap.threadID,
                            title: snap.title,
                            goal: snap.goal,
                            outcomes: snap.outcomes,
                            members: snap.members,
                            posts: snap.posts,
                            channels: names,
                            isReadOnly: snap.isReadOnly,
                            canResolve: snap.canResolve,
                            highWaterSeq: snap.highWaterSeq
                        )
                        snapshotByEnvBoardKey[key] = updatedSnap
                        updates.append(.snapshotReplaced(updatedSnap))
                    }
                }
            case "member":
                if let membershipObj = update["membership"] as? [String: Any],
                   let member = LiveThreadBoardService.parseBoardMember(membershipObj) {
                    if let snap = current {
                        var members = snap.members
                        if let idx = members.firstIndex(where: { $0.id == member.id }) {
                            members[idx] = member
                        } else {
                            members.append(member)
                        }
                        let updatedSnap = ThreadBoardSnapshot(
                            boardID: snap.boardID,
                            threadID: snap.threadID,
                            title: snap.title,
                            goal: snap.goal,
                            outcomes: snap.outcomes,
                            members: members,
                            posts: snap.posts,
                            channels: snap.channels,
                            isReadOnly: snap.isReadOnly,
                            canResolve: snap.canResolve,
                            highWaterSeq: snap.highWaterSeq
                        )
                        snapshotByEnvBoardKey[key] = updatedSnap
                        updates.append(.snapshotReplaced(updatedSnap))
                    }
                }
            case "receipt":
                if let receiptObj = update["receipt"] as? [String: Any],
                   let eventID = receiptObj["eventId"] as? String,
                   (receiptObj["state"] as? String)?.lowercased() == "resolved" {
                    if let snap = current,
                       let idx = snap.posts.firstIndex(where: { $0.id == eventID }) {
                        var posts = snap.posts
                        let resolved = posts[idx].resolving()
                        posts[idx] = resolved
                        let updatedSnap = ThreadBoardSnapshot(
                            boardID: snap.boardID,
                            threadID: snap.threadID,
                            title: snap.title,
                            goal: snap.goal,
                            outcomes: snap.outcomes,
                            members: snap.members,
                            posts: posts,
                            channels: snap.channels,
                            isReadOnly: snap.isReadOnly,
                            canResolve: snap.canResolve,
                            highWaterSeq: snap.highWaterSeq
                        )
                        snapshotByEnvBoardKey[key] = updatedSnap
                        updates.append(.postUpserted(resolved))
                    }
                }
            case "resync":
                // Do not re-emit stale cache; trigger a fresh read + resubscribe (`P0-12`, `P1-19`).
                triggerResync = (effectiveEnvID, boardID)
            default:
                break
            }
            return (updates, subs, triggerResync, triggerResync != nil ? _onResyncNeeded : nil)
        }
        for updateItem in emitted {
            for cont in targets {
                cont.yield(updateItem)
            }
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
            for key in Array(boardIDByThreadKey.keys) where key.hasPrefix(prefix) {
                boardIDByThreadKey.removeValue(forKey: key)
            }
            environmentIDByBoardID = environmentIDByBoardID.filter { $0.value != environmentID }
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
            let firstLabel = phases.first.map { $0.capitalized } ?? "Starting…"
            event = .phaseStarted(label: firstLabel)
        case "phase_started":
            let label = (eventObj["label"] as? String) ?? (eventObj["phase"] as? String) ?? "Working…"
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

/// Thread-safe runtime store populated from inbound `projects`, `cards_*`, `thread_reset`,
/// `thread_event`, `thread_event_batch`, and `thread_pull_request` frames so live agents,
/// background work, stop targets, project scripts, and linked PRs stay authoritative without
/// modifying sibling Lane A/B/C files.
final class LiveThreadRuntimeStore: @unchecked Sendable {
    private let lock = NSLock()
    private var projectScriptsByEnvAndProject: [String: [String: [LiveProjectScriptRecord]]] = [:]
    private var childThreadsByEnv: [String: [String: LiveChildThreadRecord]] = [:]
    private var activeRunIDByEnvThread: [String: String] = [:]
    private var nativeAgentsByEnvThread: [String: [String: LiveNativeSubagentRecord]] = [:]
    private var backgroundTasksByEnvThread: [String: [String: LiveBackgroundTaskRecord]] = [:]
    private var linkedPRsByEnvThread: [String: [ThreadGitLinkedPullRequest]] = [:]

    private static func threadKey(environmentID: String, rawThreadID: String) -> String {
        "\(environmentID)::\(rawThreadID)"
    }

    func clearEnvironment(_ environmentID: String) {
        let prefix = "\(environmentID)::"
        lock.withLock {
            projectScriptsByEnvAndProject.removeValue(forKey: environmentID)
            childThreadsByEnv.removeValue(forKey: environmentID)
            activeRunIDByEnvThread = activeRunIDByEnvThread.filter { !$0.key.hasPrefix(prefix) }
            nativeAgentsByEnvThread = nativeAgentsByEnvThread.filter { !$0.key.hasPrefix(prefix) }
            backgroundTasksByEnvThread = backgroundTasksByEnvThread.filter { !$0.key.hasPrefix(prefix) }
            linkedPRsByEnvThread = linkedPRsByEnvThread.filter { !$0.key.hasPrefix(prefix) }
        }
    }

    private static func resolveTargetEnv(root: [String: Any], transportEnvironmentID: String) -> String {
        if let machine = root["machine"] as? [String: Any],
           let nodeID = (machine["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !nodeID.isEmpty {
            return nodeID
        }
        return transportEnvironmentID
    }

    func handleFrame(_ frameType: String, root: [String: Any], environmentID: String) {
        let targetEnv = Self.resolveTargetEnv(root: root, transportEnvironmentID: environmentID)
        switch frameType {
        case "projects":
            guard let projects = root["projects"] as? [[String: Any]] else { return }
            var byProject: [String: [LiveProjectScriptRecord]] = [:]
            for proj in projects {
                guard let pid = proj["id"] as? String, !pid.isEmpty,
                      let rawScripts = proj["scripts"] as? [[String: Any]] else { continue }
                let parsed: [LiveProjectScriptRecord] = rawScripts.compactMap { s in
                    guard let id = s["id"] as? String, !id.isEmpty,
                          let cmd = s["command"] as? String, !cmd.isEmpty else { return nil }
                    let name = (s["name"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? id
                    return LiveProjectScriptRecord(id: id, name: name, command: cmd)
                }
                if !parsed.isEmpty { byProject[pid] = parsed }
            }
            lock.withLock { projectScriptsByEnvAndProject[targetEnv] = byProject }

        case "cards_reset":
            let cards = (root["cards"] as? [[String: Any]]) ?? []
            lock.withLock {
                childThreadsByEnv[targetEnv] = [:]
                for card in cards {
                    ingestCardLocked(card, environmentID: targetEnv)
                }
            }

        case "card_changed":
            if let card = root["card"] as? [String: Any] {
                // Rust `CardChanged` carries remote origin on `ThreadCard.machine`, not top-level `root["machine"]`.
                let cardEnv = Self.resolveTargetEnv(root: card, transportEnvironmentID: targetEnv)
                lock.withLock { ingestCardLocked(card, environmentID: cardEnv) }
            }

        case "cards_changed":
            let cards = (root["cards"] as? [[String: Any]]) ?? []
            lock.withLock {
                for card in cards {
                    let cardEnv = Self.resolveTargetEnv(root: card, transportEnvironmentID: targetEnv)
                    ingestCardLocked(card, environmentID: cardEnv)
                }
            }

        case "card_removed":
            if let tid = (root["threadId"] as? String) ?? (root["id"] as? String), !tid.isEmpty {
                let key = Self.threadKey(environmentID: targetEnv, rawThreadID: tid)
                lock.withLock {
                    childThreadsByEnv[targetEnv]?.removeValue(forKey: tid)
                    activeRunIDByEnvThread.removeValue(forKey: key)
                    linkedPRsByEnvThread.removeValue(forKey: key)
                }
            }

        case "thread_reset":
            guard let rawThreadID = root["threadId"] as? String, !rawThreadID.isEmpty else { return }
            let key = Self.threadKey(environmentID: targetEnv, rawThreadID: rawThreadID)
            let fold = root["fold"] as? [String: Any]
            let lines = (root["lines"] as? [[String: Any]]) ?? []
            lock.withLock {
                if let activeRun = fold?["activeRunId"] as? String, !activeRun.isEmpty {
                    activeRunIDByEnvThread[key] = activeRun
                } else {
                    activeRunIDByEnvThread.removeValue(forKey: key)
                }
                var nativeMap: [String: LiveNativeSubagentRecord] = [:]
                let nativeArr = (root["nativeAgents"] as? [[String: Any]])
                    ?? (fold?["nativeAgents"] as? [[String: Any]])
                    ?? []
                for entry in nativeArr {
                    if let rec = Self.parseNativeAgent(entry) {
                        nativeMap[rec.subagentID] = rec
                    }
                }
                nativeAgentsByEnvThread[key] = nativeMap
                backgroundTasksByEnvThread[key] = [:]
                for line in lines {
                    ingestThreadLineLocked(line, threadKey: key)
                }
            }

        case "thread_caught_up":
            guard let rawThreadID = root["threadId"] as? String, !rawThreadID.isEmpty else { return }
            let key = Self.threadKey(environmentID: targetEnv, rawThreadID: rawThreadID)
            let fold = root["fold"] as? [String: Any]
            let card = root["card"] as? [String: Any]
            lock.withLock {
                if let card {
                    ingestCardLocked(card, environmentID: targetEnv)
                }
                if let activeRun = (fold?["activeRunId"] as? String) ?? (card?["activeRunId"] as? String),
                   !activeRun.isEmpty {
                    activeRunIDByEnvThread[key] = activeRun
                } else if fold != nil {
                    activeRunIDByEnvThread.removeValue(forKey: key)
                }
                let nativeArr = (root["nativeAgents"] as? [[String: Any]])
                    ?? (fold?["nativeAgents"] as? [[String: Any]])
                if let nativeArr {
                    var nativeMap: [String: LiveNativeSubagentRecord] = [:]
                    for entry in nativeArr {
                        if let rec = Self.parseNativeAgent(entry) {
                            nativeMap[rec.subagentID] = rec
                        }
                    }
                    nativeAgentsByEnvThread[key] = nativeMap
                }
            }

        case "item_started":
            guard let rawThreadID = root["threadId"] as? String, !rawThreadID.isEmpty,
                  let item = root["item"] as? [String: Any] else { return }
            let key = Self.threadKey(environmentID: targetEnv, rawThreadID: rawThreadID)
            lock.withLock {
                ingestThreadLineLocked(["type": "item.started", "item": item], threadKey: key)
            }

        case "thread_event":
            guard let rawThreadID = root["threadId"] as? String, !rawThreadID.isEmpty else { return }
            let key = Self.threadKey(environmentID: targetEnv, rawThreadID: rawThreadID)
            let line = (root["line"] as? [String: Any]) ?? (root["event"] as? [String: Any]) ?? root
            lock.withLock { ingestThreadLineLocked(line, threadKey: key) }

        case "thread_event_batch":
            guard let rawThreadID = root["threadId"] as? String, !rawThreadID.isEmpty else { return }
            let key = Self.threadKey(environmentID: targetEnv, rawThreadID: rawThreadID)
            let lines = (root["lines"] as? [[String: Any]]) ?? (root["events"] as? [[String: Any]]) ?? []
            lock.withLock {
                for line in lines {
                    ingestThreadLineLocked(line, threadKey: key)
                }
            }

        case "pull_request_changed", "thread_pull_request":
            let detailObj = root["detail"] as? [String: Any]
            let rawThreadID = (root["threadId"] as? String)
                ?? (detailObj?["threadId"] as? String)
                ?? ""
            guard !rawThreadID.isEmpty else { return }
            let key = Self.threadKey(environmentID: targetEnv, rawThreadID: rawThreadID)
            var prs: [ThreadGitLinkedPullRequest] = []
            // Rust `PullRequestDetail` carries `summary: PullRequestSummary` (`forge.rs:380-413`).
            if let prObj = (detailObj?["summary"] as? [String: Any])
                ?? (detailObj?["pullRequest"] as? [String: Any])
                ?? (root["pullRequest"] as? [String: Any])
                ?? detailObj,
               let pr = Self.parseLinkedPR(prObj) {
                prs.append(pr)
            } else if let list = (root["pullRequests"] as? [[String: Any]])
                ?? (detailObj?["pullRequests"] as? [[String: Any]]) {
                prs = list.compactMap(Self.parseLinkedPR)
            }
            if !prs.isEmpty {
                lock.withLock { linkedPRsByEnvThread[key] = prs }
            }

        case "pull_request_refreshes":
            break

        default:
            break
        }
    }

    private func ingestCardLocked(_ card: [String: Any], environmentID: String) {
        guard let tid = (card["id"] as? String) ?? (card["threadId"] as? String), !tid.isEmpty else { return }
        let key = Self.threadKey(environmentID: environmentID, rawThreadID: tid)
        if let activeRun = card["activeRunId"] as? String, !activeRun.isEmpty {
            activeRunIDByEnvThread[key] = activeRun
        } else if (card["status"] as? String)?.lowercased() == "idle" {
            activeRunIDByEnvThread.removeValue(forKey: key)
        }
        if let parentObj = card["parent"] as? [String: Any],
           let parentID = parentObj["threadId"] as? String, !parentID.isEmpty {
            let title = (card["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? tid
            let statusStr = (card["status"] as? String)?.lowercased() ?? "idle"
            let status: AgentStatus = switch statusStr {
            case "running", "working": .running
            case "waiting", "needs_you", "queued": .waiting
            case "failed", "error": .failed
            case "cancelled", "interrupted": .interrupted
            default:
                (card["latestRunOutcome"] as? String)?.lowercased() == "failed" ? .failed : .completed
            }
            let updatedAt = (card["updatedAt"] as? String).flatMap(Self.parseRFC3339) ?? Date()
            let rec = LiveChildThreadRecord(
                rawThreadID: tid,
                parentRawThreadID: parentID,
                title: title,
                activeRunID: activeRunIDByEnvThread[key],
                status: status,
                updatedAt: updatedAt
            )
            childThreadsByEnv[environmentID, default: [:]][tid] = rec
        }
        if let prObj = (card["pullRequest"] as? [String: Any]) ?? (card["linkedPullRequest"] as? [String: Any]),
           let pr = Self.parseLinkedPR(prObj) {
            linkedPRsByEnvThread[key] = [pr]
        }
    }

    private func ingestThreadLineLocked(_ line: [String: Any], threadKey: String) {
        let lineType = (line["type"] as? String)?.lowercased() ?? ""
        switch lineType {
        case "run.started":
            if let runID = line["runId"] as? String, !runID.isEmpty {
                activeRunIDByEnvThread[threadKey] = runID
            }
        case "run.finished":
            if let runID = line["runId"] as? String, activeRunIDByEnvThread[threadKey] == runID {
                activeRunIDByEnvThread.removeValue(forKey: threadKey)
            }
        case "checkpoint":
            if let fold = line["fold"] as? [String: Any] {
                if let activeRun = fold["activeRunId"] as? String, !activeRun.isEmpty {
                    activeRunIDByEnvThread[threadKey] = activeRun
                } else {
                    activeRunIDByEnvThread.removeValue(forKey: threadKey)
                }
                if let nativeArr = fold["nativeAgents"] as? [[String: Any]] {
                    var map: [String: LiveNativeSubagentRecord] = [:]
                    for entry in nativeArr {
                        if let rec = Self.parseNativeAgent(entry) {
                            map[rec.subagentID] = rec
                        }
                    }
                    nativeAgentsByEnvThread[threadKey] = map
                }
            }
        case "item.started", "item.updated", "item.completed":
            let item = (line["item"] as? [String: Any]) ?? line
            let itemID = (item["itemId"] as? String) ?? (item["id"] as? String) ?? ""
            let body = (item["body"] as? [String: Any]) ?? item
            let bodyType = (body["type"] as? String)?.lowercased() ?? (item["kind"] as? String)?.lowercased() ?? ""
            let statusStr = (item["status"] as? String)?.lowercased() ?? (lineType == "item.completed" ? "completed" : "running")
            let isTerminal = statusStr == "completed" || statusStr == "failed" || statusStr == "cancelled" || statusStr == "interrupted"

            if bodyType == "subagent" || bodyType == "native_agent" {
                let subID = (body["subagentId"] as? String) ?? itemID
                let driver = Self.parseDriverString(body["driver"]) ?? "antigravity"
                let runID = (item["runId"] as? String) ?? (line["runId"] as? String) ?? activeRunIDByEnvThread[threadKey] ?? ""
                if !subID.isEmpty {
                    let title = (body["title"] as? String)?.feedTrimmedNonEmpty
                        ?? (body["prompt"] as? String)?.feedTrimmedNonEmpty
                        ?? "Subagent"
                    let task = (body["task"] as? String)?.feedTrimmedNonEmpty
                        ?? (body["progress"] as? String)?.feedTrimmedNonEmpty
                        ?? (body["result"] as? String)?.feedTrimmedNonEmpty
                        ?? (body["prompt"] as? String)?.feedTrimmedNonEmpty
                        ?? ""
                    let rec = LiveNativeSubagentRecord(
                        subagentID: subID,
                        driver: driver,
                        runID: runID,
                        title: title,
                        task: task,
                        status: Self.parseAgentStatus(statusStr),
                        updatedAt: Date()
                    )
                    nativeAgentsByEnvThread[threadKey, default: [:]][subID] = rec
                }
            } else if bodyType == "command_execution" || bodyType == "background_task" || bodyType == "monitor" {
                guard !itemID.isEmpty else { return }
                if isTerminal {
                    backgroundTasksByEnvThread[threadKey]?.removeValue(forKey: itemID)
                } else {
                    let kind: ThreadBackgroundWork.Item.Kind = switch bodyType {
                    case "command_execution": .command
                    case "monitor": .monitor
                    default: .backgroundTask
                    }
                    let label = (body["input"] as? String)?.feedTrimmedNonEmpty
                        ?? (body["command"] as? String)?.feedTrimmedNonEmpty
                        ?? (body["title"] as? String)?.feedTrimmedNonEmpty
                        ?? (body["label"] as? String)?.feedTrimmedNonEmpty
                        ?? "Background task"
                    backgroundTasksByEnvThread[threadKey, default: [:]][itemID] = LiveBackgroundTaskRecord(
                        taskID: itemID,
                        kind: kind,
                        label: label,
                        description: body["cwd"] as? String,
                        waiting: statusStr == "waiting"
                    )
                }
            }
        default:
            break
        }
    }

    // MARK: - Queries

    func projectScripts(environmentID: String, projectID: String) -> [LiveProjectScriptRecord] {
        lock.withLock {
            projectScriptsByEnvAndProject[environmentID]?[projectID] ?? []
        }
    }

    func setProjectScripts(environmentID: String, projectID: String, scripts: [LiveProjectScriptRecord]) {
        lock.withLock {
            var envMap = projectScriptsByEnvAndProject[environmentID] ?? [:]
            if scripts.isEmpty {
                envMap.removeValue(forKey: projectID)
            } else {
                envMap[projectID] = scripts
            }
            projectScriptsByEnvAndProject[environmentID] = envMap
        }
    }

    func projectScript(environmentID: String, projectID: String?, scriptID: String) -> LiveProjectScriptRecord? {
        lock.withLock {
            if let projectID,
               let match = projectScriptsByEnvAndProject[environmentID]?[projectID]?.first(where: { $0.id == scriptID }) {
                return match
            }
            for scripts in (projectScriptsByEnvAndProject[environmentID] ?? [:]).values {
                if let match = scripts.first(where: { $0.id == scriptID }) {
                    return match
                }
            }
            return nil
        }
    }

    func activeRunID(environmentID: String, rawThreadID: String) -> String? {
        lock.withLock { activeRunIDByEnvThread[Self.threadKey(environmentID: environmentID, rawThreadID: rawThreadID)] }
    }

    func childThreads(environmentID: String, parentRawThreadID: String) -> [LiveChildThreadRecord] {
        lock.withLock {
            (childThreadsByEnv[environmentID] ?? [:]).values
                .filter { $0.parentRawThreadID == parentRawThreadID }
                .sorted { $0.updatedAt > $1.updatedAt }
        }
    }

    func nativeAgents(environmentID: String, rawThreadID: String) -> [LiveNativeSubagentRecord] {
        lock.withLock {
            Array((nativeAgentsByEnvThread[Self.threadKey(environmentID: environmentID, rawThreadID: rawThreadID)] ?? [:]).values)
                .sorted { $0.updatedAt > $1.updatedAt }
        }
    }

    func backgroundTasks(environmentID: String, rawThreadID: String) -> [LiveBackgroundTaskRecord] {
        lock.withLock {
            Array((backgroundTasksByEnvThread[Self.threadKey(environmentID: environmentID, rawThreadID: rawThreadID)] ?? [:]).values)
        }
    }

    func linkedPullRequests(environmentID: String, rawThreadID: String) -> [ThreadGitLinkedPullRequest] {
        lock.withLock { linkedPRsByEnvThread[Self.threadKey(environmentID: environmentID, rawThreadID: rawThreadID)] ?? [] }
    }

    /// Resolves wire `StopAgentTarget` payloads (`crates/goat2-contracts/src/stop_agents.rs`) for `stop_agents`.
    func stopAgentTargets(
        environmentID: String,
        parentRawThreadID: String,
        subagentID: String
    ) -> [[String: Any]] {
        let key = Self.threadKey(environmentID: environmentID, rawThreadID: parentRawThreadID)
        return lock.withLock {
            // 1. Check provider-native subagent by subagentID
            if let native = nativeAgentsByEnvThread[key]?[subagentID], !native.runID.isEmpty {
                return [[
                    "kind": "native",
                    "driver": native.driver,
                    "subagentId": native.subagentID,
                    "expectedRunId": native.runID,
                ]]
            }
            // 2. Check app-owned child thread by rawThreadID
            let rawTarget = HostScopedThreadID.rawThreadID(from: subagentID)
            if let child = childThreadsByEnv[environmentID]?[rawTarget],
               let runID = child.activeRunID ?? activeRunIDByEnvThread[Self.threadKey(environmentID: environmentID, rawThreadID: rawTarget)],
               !runID.isEmpty {
                return [[
                    "kind": "thread",
                    "threadId": child.rawThreadID,
                    "expectedRunId": runID,
                ]]
            }
            return []
        }
    }

    /// Decodes `EngineDriver` whether serialized as a plain string (`"codex"`) or an ACP object
    /// (`{"acpRegistry":{"agentId":"..."}}`) (`P0-11`).
    static func parseDriverString(_ raw: Any?) -> String? {
        if let str = (raw as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !str.isEmpty {
            return str
        }
        guard let dict = raw as? [String: Any] else { return nil }
        if let acp = dict["acpRegistry"] as? [String: Any],
           let agentID = (acp["agentId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !agentID.isEmpty {
            return agentID
        }
        if let kind = (dict["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !kind.isEmpty {
            return kind
        }
        if let onlyKey = dict.keys.first, !onlyKey.isEmpty {
            if let nested = dict[onlyKey] as? [String: Any],
               let nestedID = ((nested["agentId"] as? String) ?? (nested["id"] as? String))?
                .trimmingCharacters(in: .whitespacesAndNewlines),
               !nestedID.isEmpty {
                return nestedID
            }
            return onlyKey
        }
        return nil
    }

    private static func parseNativeAgent(_ obj: [String: Any]) -> LiveNativeSubagentRecord? {
        guard let subID = obj["subagentId"] as? String, !subID.isEmpty,
              let driver = parseDriverString(obj["driver"]) else { return nil }
        let runID = (obj["runId"] as? String) ?? ""
        let title = (obj["title"] as? String)?.feedTrimmedNonEmpty
            ?? (obj["prompt"] as? String)?.feedTrimmedNonEmpty
            ?? subID
        let task = (obj["task"] as? String)?.feedTrimmedNonEmpty
            ?? (obj["progress"] as? String)?.feedTrimmedNonEmpty
            ?? (obj["result"] as? String)?.feedTrimmedNonEmpty
            ?? (obj["prompt"] as? String)?.feedTrimmedNonEmpty
            ?? ""
        let status = parseAgentStatus((obj["status"] as? String) ?? "running")
        let updatedAt = (obj["lastAt"] as? String).flatMap(parseRFC3339) ?? Date()
        return LiveNativeSubagentRecord(
            subagentID: subID,
            driver: driver,
            runID: runID,
            title: title,
            task: task,
            status: status,
            updatedAt: updatedAt
        )
    }

    private static func parseAgentStatus(_ raw: String) -> AgentStatus {
        switch raw.lowercased() {
        case "pending": return .pending
        case "running", "working", "in_progress": return .running
        case "waiting": return .waiting
        case "idle": return .idle
        case "completed", "done", "succeeded": return .completed
        case "failed", "error": return .failed
        case "cancelled": return .cancelled
        case "interrupted": return .interrupted
        default: return .completed
        }
    }

    static func parseLinkedPR(_ obj: [String: Any]) -> ThreadGitLinkedPullRequest? {
        guard let number = obj["number"] as? Int, number > 0,
              let repo = (obj["repository"] as? String) ?? (obj["repo"] as? String), !repo.isEmpty else {
            return nil
        }
        let host = (obj["host"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "github.com"
        let url = (obj["url"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "https://\(host)/\(repo)/pull/\(number)"
        return ThreadGitLinkedPullRequest(
            repository: repo,
            number: number,
            url: url,
            title: obj["title"] as? String,
            state: (obj["state"] as? String)?.lowercased() ?? "open",
            isDraft: (obj["isDraft"] as? Bool) ?? false,
            checksState: (obj["checksState"] as? String)?.lowercased(),
            additions: (obj["additions"] as? Int) ?? 0,
            deletions: (obj["deletions"] as? Int) ?? 0,
            isWatching: (obj["isWatching"] as? Bool) ?? false,
            hasConflicts: ((obj["mergeability"] as? String)?.lowercased() == "conflicting"),
            source: obj["source"] as? String,
            stackSize: obj["stackSize"] as? Int,
            depth: (obj["depth"] as? Int) ?? 0,
            projectId: obj["projectId"] as? String
        )
    }

    static func parseRFC3339(_ raw: String) -> Date? {
        let withFrac = ISO8601DateFormatter()
        withFrac.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let d = withFrac.date(from: raw) { return d }
        let plain = ISO8601DateFormatter()
        plain.formatOptions = [.withInternetDateTime]
        return plain.date(from: raw)
    }
}

/// Ephemeral IPv4 loopback-only (`127.0.0.1:0`) HTTP server for serving Pen-fetched MCP app HTML
/// documents to `WKWebView` via `http://127.0.0.1:<port>/mcp-app/<token>/<filename>`, satisfying
/// `ThreadMcpAppDocument.acceptsAsset` without ever writing HTML to disk or exposing a LAN socket.
final class LiveLoopbackAssetServer: @unchecked Sendable {
    static let shared = LiveLoopbackAssetServer()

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
    private var entriesByPath: [String: Entry] = [:]

    func register(
        environmentID: String,
        data: Data,
        contentType: String,
        filename: String,
        expiresAt: Date
    ) throws -> URL {
        let boundPort = try ensureStarted()
        let token = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
        let safeFile = filename
            .components(separatedBy: CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "._-")).inverted)
            .joined()
        let resolvedFile = safeFile.isEmpty ? "app.html" : safeFile
        let path = "/mcp-app/\(token)/\(resolvedFile)"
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

    private func ensureStarted() throws -> UInt16 {
        lock.lock()
        if listenerFD >= 0, port > 0 {
            let p = port
            lock.unlock()
            return p
        }
        #if canImport(Darwin)
        let fd = Darwin.socket(AF_INET, SOCK_STREAM, 0)
        #else
        let fd = Glibc.socket(AF_INET, Int32(SOCK_STREAM.rawValue), 0)
        #endif
        guard fd >= 0 else {
            lock.unlock()
            throw GoatCoreError.mcpAppRefused(reason: "loopback-socket-failed")
        }
        var yes: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, socklen_t(MemoryLayout<Int32>.size))
        var addr = sockaddr_in()
        #if canImport(Darwin)
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        #endif
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = 0
        addr.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))
        let bindRes = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        guard bindRes == 0, listen(fd, 16) == 0 else {
            close(fd)
            lock.unlock()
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
            lock.unlock()
            throw GoatCoreError.mcpAppRefused(reason: "loopback-port-failed")
        }
        let assignedPort = UInt16(bigEndian: boundAddr.sin_port)
        self.listenerFD = fd
        self.port = assignedPort
        lock.unlock()

        queue.async { [weak self] in
            self?.acceptLoop(listenFD: fd)
        }
        return assignedPort
    }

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
            queue.async { [weak self] in
                self?.handleClient(fd: clientFD)
            }
        }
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
