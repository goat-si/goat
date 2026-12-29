import Foundation

/// Live peer machine record projected from `HostFrame::Fleet` / `fleet_summary` / `fleet_delta`
/// for Hub Nodes and Terminal Launcher.
struct LiveHubFleetNodeRecord: Sendable, Equatable, Identifiable {
    var id: String { nodeID }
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
    let parentEnvironmentID: String
    let childEnvironmentID: String
    let remoteHost: String?
    let childKind: ThreadChildKind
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
    /// Counts the closes, so a list knows which of them it was asked for before.
    private var closeCount: UInt64 = 0
    private var closeIndexByKey: [String: UInt64] = [:]
    private static let maxRememberedCloses = 256

    /// Take one before asking a host for its terminals and hand it to reconcile with the answer.
    struct ListTicket: Sendable, Equatable { fileprivate let closeCount: UInt64 }

    func beginList() -> ListTicket { lock.withLock { ListTicket(closeCount: closeCount) } }

    func upsert(_ entry: LiveStoredTerminalSession) {
        lock.withLock {
            sessionsByCompositeKey[entry.compositeKey] = entry
        }
    }

    /// Replaces the thread's terminals with the host's list and returns the ones that are still open. A terminal closed after the
    /// list was asked for stays closed. The host may give its ID to a new terminal later, which a later list then brings.
    @discardableResult
    func reconcile(
        transportEnvironmentID: String,
        remoteNodeID: String?,
        wireThreadID: String,
        entries listed: [LiveStoredTerminalSession],
        ticket: ListTicket
    ) -> [LiveStoredTerminalSession] {
        lock.withLock {
            let entries = listed.filter { (closeIndexByKey[$0.compositeKey] ?? 0) <= ticket.closeCount }
            // An ID closed since then can belong to a new terminal by now, so the early list does not remove it either.
            let incomingKeys = Set(listed.map(\.compositeKey))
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
            return entries
        }
    }

    /// The host closed this terminal. A list it was asked for earlier may still name it.
    func close(compositeKey: String) {
        lock.withLock {
            sessionsByCompositeKey[compositeKey] = nil
            closeCount += 1
            closeIndexByKey[compositeKey] = closeCount
            if closeIndexByKey.count > Self.maxRememberedCloses {
                closeIndexByKey = closeIndexByKey.filter { $0.value + UInt64(Self.maxRememberedCloses / 2) > closeCount }
            }
        }
    }

    func replace(oldCompositeKey: String, with entry: LiveStoredTerminalSession) {
        lock.withLock {
            sessionsByCompositeKey.removeValue(forKey: oldCompositeKey)
            sessionsByCompositeKey[entry.compositeKey] = entry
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
