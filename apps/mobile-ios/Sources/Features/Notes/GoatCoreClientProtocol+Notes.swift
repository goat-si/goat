import Foundation

// MARK: - Notes Models

public enum GoatNoteStatus: String, Sendable, Equatable, Hashable, CaseIterable {
    case idea
    case doing
    case done

    public var label: String {
        switch self {
        case .idea: "Idea"
        case .doing: "Doing"
        case .done: "Done"
        }
    }

    public init(wire: String?) {
        switch wire?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "doing", "active", "in_progress": self = .doing
        case "done", "completed": self = .done
        default: self = .idea
        }
    }
}

public struct GoatNoteDocument: Sendable, Equatable, Hashable {
    public let environmentID: String
    public let path: String
    public let title: String
    public let body: String
    public let status: GoatNoteStatus
    public let pinned: Bool
    public let revision: String?
    public let updatedAt: String?

    public init(
        environmentID: String,
        path: String,
        title: String,
        body: String,
        status: GoatNoteStatus = .idea,
        pinned: Bool = false,
        revision: String? = nil,
        updatedAt: String? = nil
    ) {
        self.environmentID = environmentID
        self.path = path
        self.title = title
        self.body = body
        self.status = status
        self.pinned = pinned
        self.revision = revision
        self.updatedAt = updatedAt
    }

    public var folder: String? {
        let parts = path.split(separator: "/").map(String.init)
        return parts.count > 1 ? parts.dropLast().joined(separator: "/") : nil
    }

    public var previewLine: String? {
        body
            .split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first(where: { !$0.isEmpty && !$0.hasPrefix("#") && $0 != "---" })
            .map { String($0.prefix(140)) }
    }

    public func encodeRemoteNoteJSON() -> String {
        var payload: [String: Any] = [
            "environmentId": environmentID,
            "path": path,
            "title": title,
            "body": body,
            "status": status.rawValue,
            "pinned": pinned,
        ]
        if let revision { payload["revision"] = revision }
        if let updatedAt { payload["updatedAt"] = updatedAt }
        return LiveGoatCoreClientProjections.encodeJSON(payload)
    }

    public static func decodeRemoteNoteJSON(
        _ rawJSON: String,
        fallbackEnvironmentID: String,
        fallbackPath: String
    ) -> GoatNoteDocument? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return nil }
        let envID = (root["environmentId"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? fallbackEnvironmentID
        let path = (root["path"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? fallbackPath
        let last = path.split(separator: "/").last.map(String.init) ?? path
        let fallbackTitle = last.hasSuffix(".md") ? String(last.dropLast(3)) : last
        let title = (root["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? fallbackTitle
        let body = (root["body"] as? String)
            ?? (root["contents"] as? String)
            ?? (root["content"] as? String)
            ?? ""
        let status = GoatNoteStatus(wire: root["status"] as? String)
        let pinned = (root["pinned"] as? Bool) ?? false
        let revision = (root["revision"] as? String) ?? (root["version"] as? String)
        let updatedAt = root["updatedAt"] as? String
        return GoatNoteDocument(
            environmentID: envID,
            path: path,
            title: title,
            body: body,
            status: status,
            pinned: pinned,
            revision: revision,
            updatedAt: updatedAt
        )
    }
}

public struct GoatNoteFeedSnapshot: Sendable, Equatable {
    public let notes: [NotesListRow]
    public let truncated: Bool
    public let canEdit: Bool
    public let canStartWork: Bool

    public init(
        notes: [NotesListRow],
        truncated: Bool = false,
        canEdit: Bool = false,
        canStartWork: Bool = false
    ) {
        self.notes = notes
        self.truncated = truncated
        self.canEdit = canEdit
        self.canStartWork = canStartWork
    }
}

public enum GoatNoteWriteOutcome: Sendable, Equatable {
    case saved(GoatNoteDocument)
    case conflict(current: GoatNoteDocument)
}

public struct GoatNoteWorkHost: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let isHub: Bool

    public init(id: String, label: String, isHub: Bool) {
        self.id = id
        self.label = label
        self.isHub = isHub
    }
}

public struct GoatNoteWorkProject: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let environmentID: String
    public let title: String
    public let workspaceRoot: String

    public init(id: String, environmentID: String, title: String, workspaceRoot: String) {
        self.id = id
        self.environmentID = environmentID
        self.title = title
        self.workspaceRoot = workspaceRoot
    }
}

public struct GoatNoteWorkModelOption: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let providerLabel: String

    public init(id: String, label: String, providerLabel: String) {
        self.id = id
        self.label = label
        self.providerLabel = providerLabel
    }
}

public struct GoatNoteWorkTargetsSnapshot: Sendable, Equatable {
    public let hosts: [GoatNoteWorkHost]
    public let projectsByHost: [String: [GoatNoteWorkProject]]
    public let modelsByHost: [String: [GoatNoteWorkModelOption]]

    public init(
        hosts: [GoatNoteWorkHost],
        projectsByHost: [String: [GoatNoteWorkProject]],
        modelsByHost: [String: [GoatNoteWorkModelOption]]
    ) {
        self.hosts = hosts
        self.projectsByHost = projectsByHost
        self.modelsByHost = modelsByHost
    }
}

// MARK: - Durable Rust Notes Outbox & Revocation Store (`NotesStoreHandle`)

public enum GoatRevokedEnvReason: String, Sendable, Equatable, Hashable, CaseIterable {
    case ws4401 = "ws-4401"
    case roomRevoked = "room-revoked"
    case sealedKeyLost = "sealed-key-lost"
    case environmentRemoved = "environment-removed"
}

public struct GoatRevokedEnvTombstone: Sendable, Equatable, Hashable {
    public let environmentID: String
    public let reason: GoatRevokedEnvReason
    public let revokedAtMs: UInt64
    public let active: Bool
    public let generation: UInt64

    public init(
        environmentID: String,
        reason: GoatRevokedEnvReason,
        revokedAtMs: UInt64,
        active: Bool,
        generation: UInt64
    ) {
        self.environmentID = environmentID
        self.reason = reason
        self.revokedAtMs = revokedAtMs
        self.active = active
        self.generation = generation
    }
}

public struct GoatNoteOutboxEntry: Sendable, Equatable {
    public let environmentID: String
    public let path: String
    public var title: String?
    public var body: String
    public var status: GoatNoteStatus
    public var tags: [String]
    public var baseRevision: String?
    public var localUpdatedAtMs: UInt64
    public var inFlight: Bool
    public var conflictCurrent: GoatNoteDocument?
    public var conflictRemoteJSON: String?
    public var lastError: String?

    public init(
        environmentID: String,
        path: String,
        title: String? = nil,
        body: String,
        status: GoatNoteStatus,
        tags: [String] = [],
        baseRevision: String?,
        localUpdatedAtMs: UInt64 = 0,
        inFlight: Bool = false,
        conflictCurrent: GoatNoteDocument? = nil,
        conflictRemoteJSON: String? = nil,
        lastError: String? = nil
    ) {
        self.environmentID = environmentID
        self.path = path
        self.title = title
        self.body = body
        self.status = status
        self.tags = tags
        self.baseRevision = baseRevision
        self.localUpdatedAtMs = localUpdatedAtMs
        self.inFlight = inFlight
        self.conflictCurrent = conflictCurrent
        self.conflictRemoteJSON = conflictRemoteJSON
        self.lastError = lastError
    }

    public var isConflict: Bool { conflictCurrent != nil || conflictRemoteJSON != nil }
}

/// Pure-Swift backend seam matching Rust `NotesStoreHandle` (`crates/goat2-client-ffi/src/domains_parity_ffi/notes.rs`).
public protocol GoatNotesOutboxBackend: AnyObject, Sendable {
    func enqueueNoteOutbox(
        environmentID: String,
        path: String,
        title: String?,
        body: String,
        status: GoatNoteStatus?,
        tags: [String],
        baseRevision: String?,
        nowMs: UInt64
    ) throws -> GoatNoteOutboxEntry

    func listNoteOutbox(environmentID: String?) throws -> [GoatNoteOutboxEntry]
    func markNoteOutboxInFlight(environmentID: String, path: String) throws -> GoatNoteOutboxEntry
    func ackNoteOutbox(
        environmentID: String,
        path: String,
        sentUpdatedAtMs: UInt64,
        newRevision: String
    ) throws -> GoatNoteOutboxEntry?
    func markNoteOutboxConflict(
        environmentID: String,
        path: String,
        remoteNoteJSON: String
    ) throws -> GoatNoteOutboxEntry
    func resolveNoteOutboxConflict(
        environmentID: String,
        path: String,
        keepMine: Bool,
        newBaseRevision: String?
    ) throws -> GoatNoteOutboxEntry?
    func removeNoteOutbox(environmentID: String, path: String) throws -> Bool
    func revokeEnvironment(
        environmentID: String,
        reason: GoatRevokedEnvReason,
        nowMs: UInt64
    ) throws -> GoatRevokedEnvTombstone
    func reinstateEnvironment(environmentID: String) throws -> GoatRevokedEnvTombstone?
    func getRevokedEnvTombstone(environmentID: String) throws -> GoatRevokedEnvTombstone?
    func isEnvironmentRevoked(environmentID: String) throws -> Bool
    func listRevokedEnvs() throws -> [GoatRevokedEnvTombstone]
}

/// Minimal non-persistent fallback backend used ONLY when `GoatClientCore` (`NotesStoreHandle`)
/// is not linked (Preview / macOS SwiftPM tests). Production iOS uses `RustNotesOutboxBackend`.
private final class EphemeralNotesOutboxBackend: GoatNotesOutboxBackend, @unchecked Sendable {
    private let lock = NSLock()
    private var rows: [String: (entry: GoatNoteOutboxEntry, flightTs: UInt64?)] = [:]
    private var tombstones: [String: GoatRevokedEnvTombstone] = [:]
    private static func key(_ env: String, _ path: String) -> String { "\(env)::\(path)" }

    func enqueueNoteOutbox(
        environmentID: String, path: String, title: String?, body: String,
        status: GoatNoteStatus?, tags: [String], baseRevision: String?, nowMs: UInt64
    ) throws -> GoatNoteOutboxEntry {
        try lock.withLock {
            if let t = tombstones[environmentID], t.active || nowMs <= t.revokedAtMs {
                throw GoatCoreError.rpcFailure(message: "environment `\(environmentID)` revoked")
            }
            let k = Self.key(environmentID, path)
            let prev = rows[k]
            let next = GoatNoteOutboxEntry(
                environmentID: environmentID, path: path, title: title ?? prev?.entry.title,
                body: body, status: status ?? prev?.entry.status ?? .idea, tags: tags,
                baseRevision: prev?.entry.baseRevision ?? baseRevision,
                localUpdatedAtMs: prev.map { max(nowMs, $0.entry.localUpdatedAtMs &+ 1) } ?? nowMs,
                inFlight: prev?.entry.inFlight ?? false,
                conflictCurrent: prev?.entry.conflictCurrent,
                conflictRemoteJSON: prev?.entry.conflictRemoteJSON,
                lastError: prev?.entry.lastError
            )
            rows[k] = (next, prev?.flightTs)
            return next
        }
    }

    func listNoteOutbox(environmentID: String?) throws -> [GoatNoteOutboxEntry] {
        lock.withLock {
            rows.values.map(\.entry)
                .filter { e in environmentID.map { e.environmentID == $0 } ?? true }
                .sorted { $0.localUpdatedAtMs != $1.localUpdatedAtMs ? $0.localUpdatedAtMs < $1.localUpdatedAtMs : $0.path < $1.path }
        }
    }

    func markNoteOutboxInFlight(environmentID: String, path: String) throws -> GoatNoteOutboxEntry {
        try lock.withLock {
            if tombstones[environmentID]?.active == true { throw GoatCoreError.rpcFailure(message: "environment revoked") }
            let k = Self.key(environmentID, path)
            guard var row = rows[k] else { throw GoatCoreError.rpcFailure(message: "missing entry") }
            if row.entry.isConflict || row.entry.inFlight { throw GoatCoreError.rpcFailure(message: "already in-flight or conflicted") }
            row.entry.inFlight = true
            row.flightTs = row.entry.localUpdatedAtMs
            rows[k] = row
            return row.entry
        }
    }

    func ackNoteOutbox(environmentID: String, path: String, sentUpdatedAtMs: UInt64, newRevision: String) throws -> GoatNoteOutboxEntry? {
        try lock.withLock {
            if newRevision.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                throw GoatCoreError.rpcFailure(message: "new_revision must be non-empty")
            }
            let k = Self.key(environmentID, path)
            guard var row = rows[k] else { return nil }
            guard !row.entry.isConflict, row.entry.inFlight, row.flightTs == sentUpdatedAtMs,
                  row.entry.localUpdatedAtMs >= sentUpdatedAtMs else { return row.entry }
            if row.entry.localUpdatedAtMs == sentUpdatedAtMs { rows.removeValue(forKey: k); return nil }
            row.entry.baseRevision = newRevision
            row.entry.inFlight = false
            row.flightTs = nil
            rows[k] = row
            return row.entry
        }
    }

    func markNoteOutboxConflict(environmentID: String, path: String, remoteNoteJSON: String) throws -> GoatNoteOutboxEntry {
        try lock.withLock {
            let k = Self.key(environmentID, path)
            guard var row = rows[k] else { throw GoatCoreError.rpcFailure(message: "missing entry") }
            row.entry.inFlight = false
            row.entry.conflictRemoteJSON = remoteNoteJSON
            row.entry.conflictCurrent = GoatNoteDocument.decodeRemoteNoteJSON(
                remoteNoteJSON,
                fallbackEnvironmentID: environmentID,
                fallbackPath: path
            ) ?? GoatNoteDocument(
                environmentID: environmentID,
                path: path,
                title: row.entry.title ?? path,
                body: "",
                status: row.entry.status,
                revision: nil
            )
            row.entry.lastError = "This note changed on the hub. Compare versions to resolve."
            row.flightTs = nil
            rows[k] = row
            return row.entry
        }
    }

    func resolveNoteOutboxConflict(environmentID: String, path: String, keepMine: Bool, newBaseRevision: String?) throws -> GoatNoteOutboxEntry? {
        try lock.withLock {
            let k = Self.key(environmentID, path)
            guard var row = rows[k] else { throw GoatCoreError.rpcFailure(message: "missing entry") }
            guard row.entry.isConflict else { throw GoatCoreError.rpcFailure(message: "entry not in conflict") }
            if !keepMine { rows.removeValue(forKey: k); return nil }
            row.entry.baseRevision = newBaseRevision
            row.entry.conflictCurrent = nil
            row.entry.conflictRemoteJSON = nil
            row.entry.inFlight = false
            row.entry.lastError = nil
            row.flightTs = nil
            rows[k] = row
            return row.entry
        }
    }

    func removeNoteOutbox(environmentID: String, path: String) throws -> Bool {
        lock.withLock { rows.removeValue(forKey: Self.key(environmentID, path)) != nil }
    }

    func revokeEnvironment(environmentID: String, reason: GoatRevokedEnvReason, nowMs: UInt64) throws -> GoatRevokedEnvTombstone {
        lock.withLock {
            let prev = tombstones[environmentID]
            let t = GoatRevokedEnvTombstone(
                environmentID: environmentID, reason: reason, revokedAtMs: max(prev?.revokedAtMs ?? 0, nowMs),
                active: (reason == .ws4401 || reason == .roomRevoked) || (prev?.active ?? false),
                generation: (prev?.generation ?? 0) &+ 1
            )
            tombstones[environmentID] = t
            rows = rows.filter { $0.value.entry.environmentID != environmentID }
            return t
        }
    }

    func reinstateEnvironment(environmentID: String) throws -> GoatRevokedEnvTombstone? {
        lock.withLock {
            guard let p = tombstones[environmentID] else { return nil }
            let next = GoatRevokedEnvTombstone(environmentID: p.environmentID, reason: p.reason, revokedAtMs: p.revokedAtMs, active: false, generation: p.generation)
            tombstones[environmentID] = next
            return next
        }
    }

    func getRevokedEnvTombstone(environmentID: String) throws -> GoatRevokedEnvTombstone? { lock.withLock { tombstones[environmentID] } }
    func isEnvironmentRevoked(environmentID: String) throws -> Bool { lock.withLock { tombstones[environmentID]?.active == true } }
    func listRevokedEnvs() throws -> [GoatRevokedEnvTombstone] { lock.withLock { Array(tombstones.values) } }
}

/// Dynamic client-forwarding backend that resolves `client.notesOutboxBackend` on every call
/// so deferred/gated clients never pin a screen to `GoatNotesOutboxStore.shared` or leak across cutover gates.
private final class ClientForwardingNotesOutboxBackend: GoatNotesOutboxBackend, @unchecked Sendable {
    private let client: any GoatCoreClientProtocol

    init(client: any GoatCoreClientProtocol) {
        self.client = client
    }

    private func resolve(operation: String) throws -> any GoatNotesOutboxBackend {
        if let backend = client.notesOutboxBackend {
            return backend
        }
        if client.allowsEphemeralNotesOutboxFallback {
            return GoatNotesOutboxStore.shared.underlyingBackend
        }
        throw GoatCoreError.coreBindingNotAttached(operation: operation)
    }

    func enqueueNoteOutbox(
        environmentID: String, path: String, title: String?, body: String,
        status: GoatNoteStatus?, tags: [String], baseRevision: String?, nowMs: UInt64
    ) throws -> GoatNoteOutboxEntry {
        try resolve(operation: "NotesStoreHandle.enqueueNoteOutbox").enqueueNoteOutbox(
            environmentID: environmentID, path: path, title: title, body: body,
            status: status, tags: tags, baseRevision: baseRevision, nowMs: nowMs
        )
    }

    func listNoteOutbox(environmentID: String?) throws -> [GoatNoteOutboxEntry] {
        try resolve(operation: "NotesStoreHandle.listNoteOutbox").listNoteOutbox(environmentID: environmentID)
    }

    func markNoteOutboxInFlight(environmentID: String, path: String) throws -> GoatNoteOutboxEntry {
        try resolve(operation: "NotesStoreHandle.markNoteOutboxInFlight").markNoteOutboxInFlight(environmentID: environmentID, path: path)
    }

    func ackNoteOutbox(environmentID: String, path: String, sentUpdatedAtMs: UInt64, newRevision: String) throws -> GoatNoteOutboxEntry? {
        try resolve(operation: "NotesStoreHandle.ackNoteOutbox").ackNoteOutbox(
            environmentID: environmentID, path: path, sentUpdatedAtMs: sentUpdatedAtMs, newRevision: newRevision
        )
    }

    func markNoteOutboxConflict(environmentID: String, path: String, remoteNoteJSON: String) throws -> GoatNoteOutboxEntry {
        try resolve(operation: "NotesStoreHandle.markNoteOutboxConflict").markNoteOutboxConflict(
            environmentID: environmentID, path: path, remoteNoteJSON: remoteNoteJSON
        )
    }

    func resolveNoteOutboxConflict(environmentID: String, path: String, keepMine: Bool, newBaseRevision: String?) throws -> GoatNoteOutboxEntry? {
        try resolve(operation: "NotesStoreHandle.resolveNoteOutboxConflict").resolveNoteOutboxConflict(
            environmentID: environmentID, path: path, keepMine: keepMine, newBaseRevision: newBaseRevision
        )
    }

    func removeNoteOutbox(environmentID: String, path: String) throws -> Bool {
        try resolve(operation: "NotesStoreHandle.removeNoteOutbox").removeNoteOutbox(environmentID: environmentID, path: path)
    }

    func revokeEnvironment(environmentID: String, reason: GoatRevokedEnvReason, nowMs: UInt64) throws -> GoatRevokedEnvTombstone {
        try resolve(operation: "NotesStoreHandle.revokeEnvironment").revokeEnvironment(
            environmentID: environmentID, reason: reason, nowMs: nowMs
        )
    }

    func reinstateEnvironment(environmentID: String) throws -> GoatRevokedEnvTombstone? {
        try resolve(operation: "NotesStoreHandle.reinstateEnvironment").reinstateEnvironment(environmentID: environmentID)
    }

    func getRevokedEnvTombstone(environmentID: String) throws -> GoatRevokedEnvTombstone? {
        try resolve(operation: "NotesStoreHandle.getRevokedEnvTombstone").getRevokedEnvTombstone(environmentID: environmentID)
    }

    func isEnvironmentRevoked(environmentID: String) throws -> Bool {
        try resolve(operation: "NotesStoreHandle.isEnvironmentRevoked").isEnvironmentRevoked(environmentID: environmentID)
    }

    func listRevokedEnvs() throws -> [GoatRevokedEnvTombstone] {
        try resolve(operation: "NotesStoreHandle.listRevokedEnvs").listRevokedEnvs()
    }
}

/// Thin facade delegating durable note outbox, conflict state, and environment revocation tombstones
/// to Rust `NotesStoreHandle` (`shell-store.sqlite`) via `GoatNotesOutboxBackend`.
public final class GoatNotesOutboxStore: @unchecked Sendable {
    public static let shared = GoatNotesOutboxStore()

    private let backend: any GoatNotesOutboxBackend

    var underlyingBackend: any GoatNotesOutboxBackend { backend }

    public init(backend: (any GoatNotesOutboxBackend)? = nil) {
        self.backend = backend ?? EphemeralNotesOutboxBackend()
    }

    public static func forClient(_ client: any GoatCoreClientProtocol) -> GoatNotesOutboxStore {
        GoatNotesOutboxStore(backend: ClientForwardingNotesOutboxBackend(client: client))
    }

    private static func nowMs() -> UInt64 {
        UInt64(max(0, Date().timeIntervalSince1970 * 1000.0))
    }

    public func enqueue(
        environmentID: String,
        path: String,
        title: String? = nil,
        body: String,
        status: GoatNoteStatus? = nil,
        tags: [String] = [],
        baseRevision: String? = nil,
        nowMs: UInt64? = nil
    ) throws -> GoatNoteOutboxEntry {
        try backend.enqueueNoteOutbox(
            environmentID: environmentID,
            path: path,
            title: title,
            body: body,
            status: status,
            tags: tags,
            baseRevision: baseRevision,
            nowMs: nowMs ?? Self.nowMs()
        )
    }

    public func list(environmentID: String? = nil) throws -> [GoatNoteOutboxEntry] {
        try backend.listNoteOutbox(environmentID: environmentID)
    }

    public func markInFlight(environmentID: String, path: String) throws -> GoatNoteOutboxEntry {
        try backend.markNoteOutboxInFlight(environmentID: environmentID, path: path)
    }

    public func ack(
        environmentID: String,
        path: String,
        sentUpdatedAtMs: UInt64,
        newRevision: String
    ) throws -> GoatNoteOutboxEntry? {
        try backend.ackNoteOutbox(
            environmentID: environmentID,
            path: path,
            sentUpdatedAtMs: sentUpdatedAtMs,
            newRevision: newRevision
        )
    }

    public func markConflict(
        environmentID: String,
        path: String,
        remote: GoatNoteDocument
    ) throws -> GoatNoteOutboxEntry {
        try backend.markNoteOutboxConflict(
            environmentID: environmentID,
            path: path,
            remoteNoteJSON: remote.encodeRemoteNoteJSON()
        )
    }

    public func resolveConflict(
        environmentID: String,
        path: String,
        keepMine: Bool,
        newBaseRevision: String?
    ) throws -> GoatNoteOutboxEntry? {
        try backend.resolveNoteOutboxConflict(
            environmentID: environmentID,
            path: path,
            keepMine: keepMine,
            newBaseRevision: newBaseRevision
        )
    }

    @discardableResult
    public func removeNoteOutbox(environmentID: String, path: String) throws -> Bool {
        try backend.removeNoteOutbox(environmentID: environmentID, path: path)
    }

    public func revokeEnv(
        environmentID: String,
        reason: GoatRevokedEnvReason,
        nowMs: UInt64? = nil
    ) throws -> GoatRevokedEnvTombstone {
        try backend.revokeEnvironment(
            environmentID: environmentID,
            reason: reason,
            nowMs: nowMs ?? Self.nowMs()
        )
    }

    public func reinstateEnv(environmentID: String) throws -> GoatRevokedEnvTombstone? {
        try backend.reinstateEnvironment(environmentID: environmentID)
    }

    public func isRevokedEnv(environmentID: String) throws -> Bool {
        try backend.isEnvironmentRevoked(environmentID: environmentID)
    }

    public func revokedEnvTombstone(environmentID: String) throws -> GoatRevokedEnvTombstone? {
        try backend.getRevokedEnvTombstone(environmentID: environmentID)
    }

    public func listRevokedEnvs() throws -> [GoatRevokedEnvTombstone] {
        try backend.listRevokedEnvs()
    }

    // Convenience accessors preserving existing call-site compatibility.

    public func entry(environmentID: String, path: String) -> GoatNoteOutboxEntry? {
        (try? backend.listNoteOutbox(environmentID: environmentID))?
            .first(where: { $0.path == path })
    }

    public func entries(environmentID: String) -> [GoatNoteOutboxEntry] {
        ((try? backend.listNoteOutbox(environmentID: environmentID)) ?? [])
            .sorted { $0.path < $1.path }
    }

    public func upsert(_ entry: GoatNoteOutboxEntry) {
        let ts = entry.localUpdatedAtMs > 0 ? entry.localUpdatedAtMs : Self.nowMs()
        _ = try? backend.removeNoteOutbox(environmentID: entry.environmentID, path: entry.path)
        _ = try? backend.enqueueNoteOutbox(
            environmentID: entry.environmentID,
            path: entry.path,
            title: entry.title,
            body: entry.body,
            status: entry.status,
            tags: entry.tags,
            baseRevision: entry.baseRevision,
            nowMs: ts
        )
        if let remote = entry.conflictCurrent {
            _ = try? backend.markNoteOutboxConflict(
                environmentID: entry.environmentID,
                path: entry.path,
                remoteNoteJSON: entry.conflictRemoteJSON ?? remote.encodeRemoteNoteJSON()
            )
        }
    }

    public func remove(environmentID: String, path: String) {
        _ = try? backend.removeNoteOutbox(environmentID: environmentID, path: path)
    }

    public func clearAll() {
        let all = (try? backend.listNoteOutbox(environmentID: nil)) ?? []
        for entry in all {
            _ = try? backend.removeNoteOutbox(environmentID: entry.environmentID, path: entry.path)
        }
    }
}

// MARK: - Protocol Contract

public protocol GoatCoreNotesCalling: Sendable {
    /// Whether this client can author/save notes on a connected hub (never resolves deferred clients synchronously).
    var canEditNotes: Bool { get }
    /// Durable Rust `NotesStoreHandle` backend sharing `CacheShellHandle`, when available.
    var notesOutboxBackend: (any GoatNotesOutboxBackend)? { get }
    /// True only for Preview / non-Rust test clients allowed to use the ephemeral in-memory fallback.
    var allowsEphemeralNotesOutboxFallback: Bool { get }
    func isNotesEnvironmentRevoked(environmentID: String) throws -> Bool
    func loadNotesFeed(environmentID: String) async throws -> GoatNoteFeedSnapshot
    func readNote(environmentID: String, path: String) async throws -> GoatNoteDocument
    func writeNote(
        environmentID: String,
        path: String,
        body: String,
        status: GoatNoteStatus,
        baseRevision: String?
    ) async throws -> GoatNoteWriteOutcome
    func deleteNote(environmentID: String, path: String, baseRevision: String?) async throws
    func loadNoteWorkTargets(environmentID: String) async throws -> GoatNoteWorkTargetsSnapshot
    func startWorkFromNote(
        environmentID: String,
        path: String,
        targetEnvironmentID: String,
        projectID: String,
        modelID: String?,
        clientRequestID: String
    ) async throws -> GoatThreadRef
}

public extension GoatCoreNotesCalling {
    var canEditNotes: Bool { false }
    var notesOutboxBackend: (any GoatNotesOutboxBackend)? { nil }
    var allowsEphemeralNotesOutboxFallback: Bool { true }

    func isNotesEnvironmentRevoked(environmentID: String) throws -> Bool {
        if let backend = notesOutboxBackend {
            return try backend.isEnvironmentRevoked(environmentID: environmentID)
        }
        return allowsEphemeralNotesOutboxFallback
            ? try GoatNotesOutboxStore.shared.isRevokedEnv(environmentID: environmentID)
            : false
    }

    func loadNotesFeed(environmentID: String) async throws -> GoatNoteFeedSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadNotesFeed(\(environmentID))")
    }

    func readNote(environmentID: String, path: String) async throws -> GoatNoteDocument {
        throw GoatCoreError.coreBindingNotAttached(operation: "readNote(\(environmentID), \(path))")
    }

    func writeNote(
        environmentID: String,
        path: String,
        body: String,
        status: GoatNoteStatus,
        baseRevision: String?
    ) async throws -> GoatNoteWriteOutcome {
        throw GoatCoreError.coreBindingNotAttached(operation: "writeNote(\(environmentID), \(path))")
    }

    func deleteNote(environmentID: String, path: String, baseRevision: String?) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "deleteNote(\(environmentID), \(path))")
    }

    func loadNoteWorkTargets(environmentID: String) async throws -> GoatNoteWorkTargetsSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadNoteWorkTargets(\(environmentID))")
    }

    func startWorkFromNote(
        environmentID: String,
        path: String,
        targetEnvironmentID: String,
        projectID: String,
        modelID: String?,
        clientRequestID: String
    ) async throws -> GoatThreadRef {
        throw GoatCoreError.coreBindingNotAttached(operation: "startWorkFromNote(\(environmentID), \(path))")
    }
}

// MARK: - LiveGoatCoreClient Notes Relay

extension LiveGoatCoreClient {
    private static let notesRootCwd = "~/.goat/notes"
    private static let maxNoteSubfolders = 32

    /// The Rust host does not yet expose a standalone notes write `ClientFrame` (`workspace_write_file`
    /// resolves `threadId` to a thread's git worktree, never `~/.goat/notes`). Keep live hosts strictly
    /// read-only until a dedicated notes-write frame ships.
    public var canEditNotes: Bool { false }

    public var notesOutboxBackend: (any GoatNotesOutboxBackend)? {
        (bridge as? any NativeNotesOutboxBridge)?.notesOutboxBackend
    }

    public var allowsEphemeralNotesOutboxFallback: Bool {
        !UniFFINativeClientBridge.isAvailable
    }

    public func revokeNotesEnvironment(
        environmentID: String,
        reason: GoatRevokedEnvReason,
        nowMs: UInt64? = nil
    ) throws -> GoatRevokedEnvTombstone {
        let tombstone = try GoatNotesOutboxStore.forClient(self).revokeEnv(
            environmentID: environmentID,
            reason: reason,
            nowMs: nowMs
        )
        if tombstone.active {
            lock.withLock { _ = revokedEnvIDs.insert(environmentID) }
        }
        return tombstone
    }

    public func reinstateNotesEnvironment(environmentID: String) throws -> GoatRevokedEnvTombstone? {
        let reinstated = try GoatNotesOutboxStore.forClient(self).reinstateEnv(environmentID: environmentID)
        lock.withLock { _ = revokedEnvIDs.remove(environmentID) }
        return reinstated
    }

    public func isNotesEnvironmentRevoked(environmentID: String) throws -> Bool {
        if lock.withLock({ revokedEnvIDs.contains(environmentID) }) {
            return true
        }
        return try GoatNotesOutboxStore.forClient(self).isRevokedEnv(environmentID: environmentID)
    }

    public func loadNotesFeed(environmentID: String) async throws -> GoatNoteFeedSnapshot {
        // Standalone `~/.goat/notes` reads are paired-hub only: `remote_panel` requires `threadId`
        // and confines peer `workspace_list_entries` to a thread's workspace (`unary.rs:33-46`).
        let envID = try resolveEnvironmentID(explicit: environmentID)
        _ = try requireAttachedSocket(for: envID)

        let rootListing = try await listNotesDirectory(environmentID: envID, directoryPath: "")
        var rows: [NotesListRow] = []
        var seenPaths = Set<String>()
        var subfolders: [String] = []
        var seenFolders = Set<String>()
        var truncated = rootListing.truncated

        for item in rootListing.entries {
            let rawPath = Self.rawNoteEntryPath(item)
            guard !rawPath.isEmpty else { continue }
            let kind = ((item["kind"] as? String) ?? "").lowercased()
            if kind == "directory" || kind == "dir" {
                let folderName = rawPath.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
                if NotesPathValidator.isValidFolder(folderName), seenFolders.insert(folderName).inserted {
                    subfolders.append(folderName)
                }
                continue
            }
            if let row = Self.makeNoteListRow(from: item, rawPath: rawPath, folderPrefix: nil),
               seenPaths.insert(row.path).inserted {
                rows.append(row)
            }
        }

        if subfolders.count > Self.maxNoteSubfolders {
            truncated = true
        }
        for folder in subfolders.prefix(Self.maxNoteSubfolders) {
            do {
                let subListing = try await listNotesDirectory(environmentID: envID, directoryPath: folder)
                if subListing.truncated { truncated = true }
                for item in subListing.entries {
                    let rawPath = Self.rawNoteEntryPath(item)
                    guard !rawPath.isEmpty else { continue }
                    let kind = ((item["kind"] as? String) ?? "").lowercased()
                    if kind == "directory" || kind == "dir" { continue }
                    if let row = Self.makeNoteListRow(from: item, rawPath: rawPath, folderPrefix: folder),
                       seenPaths.insert(row.path).inserted {
                        rows.append(row)
                    }
                }
            } catch {
                // Keep successfully listed folders visible while flagging partial listing.
                truncated = true
            }
        }

        let botSnap = frames.botSettings.snapshot(for: envID)
        let canOperate = botSnap.canOperate(connected: true)
        return GoatNoteFeedSnapshot(
            notes: rows,
            truncated: truncated,
            canEdit: false,
            canStartWork: canOperate
        )
    }

    private func listNotesDirectory(
        environmentID: String,
        directoryPath: String
    ) async throws -> (entries: [[String: Any]], truncated: Bool) {
        let payload: [String: Any] = [
            "cwd": Self.notesRootCwd,
            "directoryPath": directoryPath,
        ]
        let raw = try await performCanonicalRPC(
            environmentID: environmentID,
            method: "workspace_list_entries",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let listing = (root["workspaceListing"] as? [String: Any]) ?? root
        let entries = (listing["notes"] as? [[String: Any]])
            ?? (listing["entries"] as? [[String: Any]])
            ?? []
        let truncated = (listing["truncated"] as? Bool) ?? false
        return (entries, truncated)
    }

    private static func rawNoteEntryPath(_ item: [String: Any]) -> String {
        ((item["path"] as? String) ?? (item["relativePath"] as? String) ?? (item["name"] as? String) ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func makeNoteListRow(
        from item: [String: Any],
        rawPath: String,
        folderPrefix: String?
    ) -> NotesListRow? {
        let normalizedPath: String = {
            if let folderPrefix, !folderPrefix.isEmpty, !rawPath.contains("/") {
                return "\(folderPrefix)/\(rawPath)"
            }
            return rawPath
        }()
        guard normalizedPath.hasSuffix(".md") else { return nil }
        let parts = normalizedPath.split(separator: "/").map(String.init)
        guard parts.count == 1 || parts.count == 2 else { return nil }
        let fileName = parts.last ?? normalizedPath
        let stem = fileName.hasSuffix(".md") ? String(fileName.dropLast(3)) : fileName
        guard !stem.isEmpty, !fileName.hasPrefix(".") else { return nil }
        let title = (item["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? stem
        let folder = parts.count > 1 ? parts.dropLast().joined(separator: "/") : nil
        let status = GoatNoteStatus(wire: item["status"] as? String).label
        let preview = (item["preview"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        let pinned = (item["pinned"] as? Bool) ?? false
        return NotesListRow(
            path: normalizedPath,
            title: title,
            preview: preview,
            folder: folder,
            status: status,
            pinned: pinned,
            sync: .synced
        )
    }

    public func readNote(environmentID: String, path: String) async throws -> GoatNoteDocument {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        _ = try requireAttachedSocket(for: envID)
        let payload: [String: Any] = [
            "cwd": Self.notesRootCwd,
            "relativePath": path,
        ]
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "workspace_read_file",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        return Self.parseNoteDocument(environmentID: envID, path: path, rawJSON: raw)
    }

    public func writeNote(
        environmentID: String,
        path: String,
        body: String,
        status: GoatNoteStatus,
        baseRevision: String?
    ) async throws -> GoatNoteWriteOutcome {
        _ = (environmentID, path, body, status, baseRevision)
        // `ClientFrame::WorkspaceWriteFile` ignores `cwd` and writes into `threadId`'s git workspace;
        // never hijack a thread workspace for standalone notes. Fail closed honestly until the host
        // exposes a dedicated notes-write RPC.
        throw GoatCoreError.rpcFailure(message: "Editing standalone notes is not supported by this host yet.")
    }

    public func deleteNote(environmentID: String, path: String, baseRevision: String?) async throws {
        _ = (environmentID, path, baseRevision)
        throw GoatCoreError.rpcFailure(message: "Deleting notes is not supported by this host yet.")
    }

    public func loadNoteWorkTargets(environmentID: String) async throws -> GoatNoteWorkTargetsSnapshot {
        let envID = try resolveEnvironmentID(explicit: environmentID)
        let hubLabel = machineDisplayName(for: envID)
        var hosts: [GoatNoteWorkHost] = [
            GoatNoteWorkHost(id: envID, label: "This hub (\(hubLabel))", isHub: true),
        ]
        let connected = lock.withLock { Set(socketIDByEnv.keys) }
        for peer in frames.catalog.liveFleetPeers(connectedTransports: connected)
            where !peer.isHidden && peer.isEnabled && peer.nodeID != envID {
            hosts.append(GoatNoteWorkHost(id: peer.nodeID, label: peer.label, isHub: false))
        }
        var projectsByHost: [String: [GoatNoteWorkProject]] = [:]
        for host in hosts {
            let list = frames.catalog.liveProjects(environmentID: host.id)
                .filter { !$0.isArchived }
                .map {
                    GoatNoteWorkProject(
                        id: $0.id,
                        environmentID: $0.environmentID,
                        title: $0.title,
                        workspaceRoot: $0.workspaceRoot
                    )
                }
            projectsByHost[host.id] = list
        }
        let allModels = frames.catalog.liveModelsByEnvironment()
        var modelsByHost: [String: [GoatNoteWorkModelOption]] = [:]
        for host in hosts {
            // Strict per-host isolation: never fall back to another host's model catalog.
            let catalog = allModels[host.id]
            modelsByHost[host.id] = (catalog?.models ?? []).map {
                GoatNoteWorkModelOption(id: $0.id, label: $0.displayName, providerLabel: $0.providerLabel)
            }
        }
        return GoatNoteWorkTargetsSnapshot(
            hosts: hosts,
            projectsByHost: projectsByHost,
            modelsByHost: modelsByHost
        )
    }

    public func startWorkFromNote(
        environmentID: String,
        path: String,
        targetEnvironmentID: String,
        projectID: String,
        modelID: String?,
        clientRequestID: String
    ) async throws -> GoatThreadRef {
        let hubEnvID = try resolveEnvironmentID(explicit: environmentID)
        let targetEnvID = targetEnvironmentID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? hubEnvID : targetEnvironmentID
        let noteBody: String
        do {
            noteBody = try await readNote(environmentID: hubEnvID, path: path).body
        } catch let readError {
            if let draft = GoatNotesOutboxStore.forClient(self).entry(environmentID: hubEnvID, path: path) {
                noteBody = draft.body
            } else {
                throw readError
            }
        }
        let prompt = noteBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? "Work on note `\(path)`."
            : "Start work from note `\(path)`:\n\n\(noteBody)"

        let project = frames.catalog.liveProjects(environmentID: targetEnvID).first(where: { $0.id == projectID })

        let (transportEnvID, remoteMachine) = try resolveNewTaskTransport(for: targetEnvID)
        var params: [String: Any] = [
            "kind": "user",
            "runtimeMode": ComposerRuntimeMode.fullAccess.rawValue,
            "interactionMode": ComposerInteractionMode.build.rawValue,
            "text": prompt,
            "title": Self.noteTitle(forPath: path),
        ]
        if let remoteMachine {
            params["machine"] = remoteMachine.wireObject
        }
        if !projectID.isEmpty {
            params["projectId"] = projectID
        }
        if let root = project?.workspaceRoot, !root.isEmpty {
            params["cwd"] = root
        }
        if let modelID, !modelID.isEmpty, modelID != "default" {
            let instanceID = frames.catalog.providerInstanceID(forModelID: modelID, environmentID: targetEnvID) ?? "default"
            params["modelSelection"] = [
                "instanceId": instanceID,
                "model": modelID,
            ]
        }
        let raw = try await performCanonicalRPC(
            environmentID: transportEnvID,
            method: "start_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: clientRequestID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        guard let rawThreadID = ((root["threadId"] as? String)
            ?? ((root["thread"] as? [String: Any])?["id"] as? String)
            ?? (root["id"] as? String))?.trimmingCharacters(in: .whitespacesAndNewlines),
              !rawThreadID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a created thread ID.")
        }
        notifyWorkspaceChanged()
        return GoatThreadRef(environmentId: targetEnvID, threadId: rawThreadID)
    }

    private static func noteTitle(forPath path: String) -> String {
        let last = path.split(separator: "/").last.map(String.init) ?? path
        return last.hasSuffix(".md") ? String(last.dropLast(3)) : last
    }

    private static func parseNoteDocument(
        environmentID: String,
        path: String,
        rawJSON: String?
    ) -> GoatNoteDocument {
        let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) ?? [:]
        let fileObj = (root["workspaceFile"] as? [String: Any])
            ?? (root["note"] as? [String: Any])
            ?? root
        let body = (fileObj["contents"] as? String)
            ?? (fileObj["content"] as? String)
            ?? (fileObj["body"] as? String)
            ?? ""
        let title = (fileObj["title"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            ?? Self.noteTitle(forPath: path)
        let status = GoatNoteStatus(wire: fileObj["status"] as? String)
        let pinned = (fileObj["pinned"] as? Bool) ?? false
        let revision = (fileObj["version"] as? String)
            ?? (fileObj["revision"] as? String)
        let updatedAt = fileObj["updatedAt"] as? String
        return GoatNoteDocument(
            environmentID: environmentID,
            path: path,
            title: title,
            body: body,
            status: status,
            pinned: pinned,
            revision: revision,
            updatedAt: updatedAt
        )
    }
}

// MARK: - CutoverGatedGoatCoreClient & DeferredLiveGoatCoreClient Forwarding

extension CutoverGatedGoatCoreClient {
    public var canEditNotes: Bool {
        cutoverGate.allowsClientStartupSync ? underlying.canEditNotes : false
    }

    public var notesOutboxBackend: (any GoatNotesOutboxBackend)? {
        cutoverGate.allowsClientStartupSync ? underlying.notesOutboxBackend : nil
    }

    public var allowsEphemeralNotesOutboxFallback: Bool {
        cutoverGate.allowsClientStartupSync && underlying.allowsEphemeralNotesOutboxFallback
    }

    public func isNotesEnvironmentRevoked(environmentID: String) throws -> Bool {
        guard cutoverGate.allowsClientStartupSync else { return false }
        return try underlying.isNotesEnvironmentRevoked(environmentID: environmentID)
    }

    public func loadNotesFeed(environmentID: String) async throws -> GoatNoteFeedSnapshot {
        try await ensureCutoverAllowed(operation: "loading notes")
        return try await underlying.loadNotesFeed(environmentID: environmentID)
    }

    public func readNote(environmentID: String, path: String) async throws -> GoatNoteDocument {
        try await ensureCutoverAllowed(operation: "reading note")
        return try await underlying.readNote(environmentID: environmentID, path: path)
    }

    public func writeNote(
        environmentID: String,
        path: String,
        body: String,
        status: GoatNoteStatus,
        baseRevision: String?
    ) async throws -> GoatNoteWriteOutcome {
        try await ensureCutoverAllowed(operation: "saving note")
        return try await underlying.writeNote(
            environmentID: environmentID,
            path: path,
            body: body,
            status: status,
            baseRevision: baseRevision
        )
    }

    public func deleteNote(environmentID: String, path: String, baseRevision: String?) async throws {
        try await ensureCutoverAllowed(operation: "deleting note")
        try await underlying.deleteNote(environmentID: environmentID, path: path, baseRevision: baseRevision)
    }

    public func loadNoteWorkTargets(environmentID: String) async throws -> GoatNoteWorkTargetsSnapshot {
        try await ensureCutoverAllowed(operation: "loading note work targets")
        return try await underlying.loadNoteWorkTargets(environmentID: environmentID)
    }

    public func startWorkFromNote(
        environmentID: String,
        path: String,
        targetEnvironmentID: String,
        projectID: String,
        modelID: String?,
        clientRequestID: String
    ) async throws -> GoatThreadRef {
        try await ensureCutoverAllowed(operation: "starting work from note")
        return try await underlying.startWorkFromNote(
            environmentID: environmentID,
            path: path,
            targetEnvironmentID: targetEnvironmentID,
            projectID: projectID,
            modelID: modelID,
            clientRequestID: clientRequestID
        )
    }
}

extension DeferredLiveGoatCoreClient {
    var canEditNotes: Bool { resolvedClientIfReady()?.canEditNotes ?? false }
    var notesOutboxBackend: (any GoatNotesOutboxBackend)? { resolvedClientIfReady()?.notesOutboxBackend }
    var allowsEphemeralNotesOutboxFallback: Bool { resolvedClientIfReady()?.allowsEphemeralNotesOutboxFallback ?? false }

    func isNotesEnvironmentRevoked(environmentID: String) throws -> Bool {
        guard let ready = resolvedClientIfReady() else { return false }
        return try ready.isNotesEnvironmentRevoked(environmentID: environmentID)
    }

    func loadNotesFeed(environmentID: String) async throws -> GoatNoteFeedSnapshot {
        try await resolveForPenPairing().loadNotesFeed(environmentID: environmentID)
    }

    func readNote(environmentID: String, path: String) async throws -> GoatNoteDocument {
        try await resolveForPenPairing().readNote(environmentID: environmentID, path: path)
    }

    func writeNote(
        environmentID: String,
        path: String,
        body: String,
        status: GoatNoteStatus,
        baseRevision: String?
    ) async throws -> GoatNoteWriteOutcome {
        try await resolveForPenPairing().writeNote(
            environmentID: environmentID,
            path: path,
            body: body,
            status: status,
            baseRevision: baseRevision
        )
    }

    func deleteNote(environmentID: String, path: String, baseRevision: String?) async throws {
        try await resolveForPenPairing().deleteNote(environmentID: environmentID, path: path, baseRevision: baseRevision)
    }

    func loadNoteWorkTargets(environmentID: String) async throws -> GoatNoteWorkTargetsSnapshot {
        try await resolveForPenPairing().loadNoteWorkTargets(environmentID: environmentID)
    }

    func startWorkFromNote(
        environmentID: String,
        path: String,
        targetEnvironmentID: String,
        projectID: String,
        modelID: String?,
        clientRequestID: String
    ) async throws -> GoatThreadRef {
        try await resolveForPenPairing().startWorkFromNote(
            environmentID: environmentID,
            path: path,
            targetEnvironmentID: targetEnvironmentID,
            projectID: projectID,
            modelID: modelID,
            clientRequestID: clientRequestID
        )
    }
}

// MARK: - PreviewGoatCoreClient Notes Support

final class PreviewNotesBacking: @unchecked Sendable {
    let lock = NSLock()
    var notesByEnv: [String: [String: GoatNoteDocument]] = [:]
    var nextRev = 2

    func ensureSeeded(environmentID: String) -> [String: GoatNoteDocument] {
        if let existing = notesByEnv[environmentID] { return existing }
        let seeded: [String: GoatNoteDocument] = [
            "standup.md": GoatNoteDocument(
                environmentID: environmentID,
                path: "standup.md",
                title: "standup",
                body: "# Weekly standup\n\n- Ship iOS live preview relay\n- Verify Notes conflict resolution",
                status: .doing,
                pinned: true,
                revision: "rev-1",
                updatedAt: "2026-12-20T08:00:00Z"
            ),
            "work/roadmap.md": GoatNoteDocument(
                environmentID: environmentID,
                path: "work/roadmap.md",
                title: "roadmap",
                body: "# Q1 Roadmap\n\nFocus on native speed and RN parity.",
                status: .idea,
                pinned: false,
                revision: "rev-1",
                updatedAt: "2026-12-19T18:00:00Z"
            ),
        ]
        notesByEnv[environmentID] = seeded
        return seeded
    }
}

extension PreviewGoatCoreClient {
    public var canEditNotes: Bool { true }

    public func loadNotesFeed(environmentID: String) async throws -> GoatNoteFeedSnapshot {
        if let forcedError { throw forcedError }
        let docs: [GoatNoteDocument] = notesBacking.lock.withLock {
            Array(notesBacking.ensureSeeded(environmentID: environmentID).values)
        }.sorted { lhs, rhs in
            if lhs.pinned != rhs.pinned { return lhs.pinned }
            return lhs.path < rhs.path
        }
        let rows = docs.map { doc in
            NotesListRow(
                path: doc.path,
                title: doc.title,
                preview: doc.previewLine,
                folder: doc.folder,
                status: doc.status.label,
                pinned: doc.pinned,
                sync: .synced
            )
        }
        return GoatNoteFeedSnapshot(notes: rows, truncated: false, canEdit: true, canStartWork: true)
    }

    public func readNote(environmentID: String, path: String) async throws -> GoatNoteDocument {
        if let forcedError { throw forcedError }
        return try notesBacking.lock.withLock {
            let map = notesBacking.ensureSeeded(environmentID: environmentID)
            guard let doc = map[path] else {
                throw GoatCoreError.rpcFailure(message: "Note '\(path)' was not found.")
            }
            return doc
        }
    }

    public func writeNote(
        environmentID: String,
        path: String,
        body: String,
        status: GoatNoteStatus,
        baseRevision: String?
    ) async throws -> GoatNoteWriteOutcome {
        if let forcedError { throw forcedError }
        return notesBacking.lock.withLock {
            var map = notesBacking.ensureSeeded(environmentID: environmentID)
            if let existing = map[path], let expected = baseRevision,
               let currentRev = existing.revision, currentRev != expected {
                return .conflict(current: existing)
            }
            let rev = "rev-\(notesBacking.nextRev)"
            notesBacking.nextRev += 1
            let last = path.split(separator: "/").last.map(String.init) ?? path
            let title = last.hasSuffix(".md") ? String(last.dropLast(3)) : last
            let saved = GoatNoteDocument(
                environmentID: environmentID,
                path: path,
                title: title,
                body: body,
                status: status,
                pinned: map[path]?.pinned ?? false,
                revision: rev,
                updatedAt: "2026-12-20T09:00:00Z"
            )
            map[path] = saved
            notesBacking.notesByEnv[environmentID] = map
            return .saved(saved)
        }
    }

    public func deleteNote(environmentID: String, path: String, baseRevision: String?) async throws {
        if let forcedError { throw forcedError }
        _ = baseRevision
        notesBacking.lock.withLock {
            var map = notesBacking.ensureSeeded(environmentID: environmentID)
            map.removeValue(forKey: path)
            notesBacking.notesByEnv[environmentID] = map
        }
    }

    public func loadNoteWorkTargets(environmentID: String) async throws -> GoatNoteWorkTargetsSnapshot {
        if let forcedError { throw forcedError }
        let hosts = [GoatNoteWorkHost(id: environmentID, label: "This hub", isHub: true)]
        let projects = [
            GoatNoteWorkProject(id: "proj-goat", environmentID: environmentID, title: "goat", workspaceRoot: "~/Developer/goat"),
        ]
        let models = [
            GoatNoteWorkModelOption(id: "gpt-5.4", label: "GPT-5.4", providerLabel: "Codex"),
        ]
        return GoatNoteWorkTargetsSnapshot(
            hosts: hosts,
            projectsByHost: [environmentID: projects],
            modelsByHost: [environmentID: models]
        )
    }

    public func startWorkFromNote(
        environmentID: String,
        path: String,
        targetEnvironmentID: String,
        projectID: String,
        modelID: String?,
        clientRequestID: String
    ) async throws -> GoatThreadRef {
        if let forcedError { throw forcedError }
        _ = (path, projectID, modelID)
        let target = targetEnvironmentID.isEmpty ? environmentID : targetEnvironmentID
        return GoatThreadRef(environmentId: target, threadId: "thr-note-\(clientRequestID.prefix(8))")
    }
}
