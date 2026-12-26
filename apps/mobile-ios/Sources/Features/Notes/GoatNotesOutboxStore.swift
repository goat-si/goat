import Foundation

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

    /// `lastError` of a conflict. It stays English here and is translated where it is shown.
    static let changedOnHubError = "This note changed on the hub. Compare versions to resolve."

    public var isConflict: Bool { conflictCurrent != nil || conflictRemoteJSON != nil }

    /// The row the Notes list adds for a new note nobody has written in yet. It holds no text.
    public var isUntouchedNewNote: Bool {
        baseRevision == nil && body.isEmpty && status == .idea && !isConflict
    }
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
    /// Makes a sent row wait again, and returns the row now held. `sentUpdatedAtMs` names the request that ended, so a
    /// late failure leaves a newer send alone. Nil clears whatever is marked.
    func clearNoteOutboxInFlight(environmentID: String, path: String, sentUpdatedAtMs: UInt64?) throws -> GoatNoteOutboxEntry?
    /// Makes every sent row of one host wait again. Returns how many there were.
    func clearHostNoteOutboxInFlight(environmentID: String) throws -> UInt64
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

/// For backends without the two clear calls. The app's Rust backend has them and never runs this. It cannot tell which
/// request set a mark, so `sentUpdatedAtMs` is not checked here.
extension GoatNotesOutboxBackend {
    func clearNoteOutboxInFlight(environmentID: String, path: String, sentUpdatedAtMs: UInt64?) throws -> GoatNoteOutboxEntry? {
        guard let live = try listNoteOutbox(environmentID: environmentID).first(where: { $0.path == path }) else { return nil }
        guard live.inFlight, !live.isConflict else { return live }
        // A conflict that keeps "mine" ends as the same row, waiting.
        let marker = GoatNoteDocument(
            environmentID: environmentID, path: path, title: live.title ?? path, body: "", status: live.status, revision: live.baseRevision
        )
        _ = try markNoteOutboxConflict(environmentID: environmentID, path: path, remoteNoteJSON: marker.encodeRemoteNoteJSON())
        return try resolveNoteOutboxConflict(environmentID: environmentID, path: path, keepMine: true, newBaseRevision: live.baseRevision)
    }

    func clearHostNoteOutboxInFlight(environmentID: String) throws -> UInt64 {
        let sent = try listNoteOutbox(environmentID: environmentID).filter { $0.inFlight && !$0.isConflict }
        for row in sent { _ = try clearNoteOutboxInFlight(environmentID: environmentID, path: row.path, sentUpdatedAtMs: nil) }
        return UInt64(sent.count)
    }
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
            row.entry.lastError = GoatNoteOutboxEntry.changedOnHubError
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

    func clearNoteOutboxInFlight(environmentID: String, path: String, sentUpdatedAtMs: UInt64?) throws -> GoatNoteOutboxEntry? {
        lock.withLock {
            let k = Self.key(environmentID, path)
            guard var row = rows[k] else { return nil }
            guard row.entry.inFlight, sentUpdatedAtMs == nil || sentUpdatedAtMs == row.flightTs else { return row.entry }
            row.entry.inFlight = false
            row.flightTs = nil
            rows[k] = row
            return row.entry
        }
    }

    func clearHostNoteOutboxInFlight(environmentID: String) throws -> UInt64 {
        lock.withLock {
            let sent = rows.filter { $0.value.entry.environmentID == environmentID && $0.value.entry.inFlight }
            for (k, var row) in sent {
                row.entry.inFlight = false
                row.flightTs = nil
                rows[k] = row
            }
            return UInt64(sent.count)
        }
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

    func clearNoteOutboxInFlight(environmentID: String, path: String, sentUpdatedAtMs: UInt64?) throws -> GoatNoteOutboxEntry? {
        try resolve(operation: "NotesStoreHandle.clearInFlight").clearNoteOutboxInFlight(
            environmentID: environmentID, path: path, sentUpdatedAtMs: sentUpdatedAtMs
        )
    }

    func clearHostNoteOutboxInFlight(environmentID: String) throws -> UInt64 {
        try resolve(operation: "NotesStoreHandle.clearHostInFlight").clearHostNoteOutboxInFlight(environmentID: environmentID)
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

    /// Makes an in-flight row sendable again and leaves its text alone. Allowed for a revoked hub too, so its draft is not
    /// stuck once the phone is paired again.
    @discardableResult
    public func releaseInFlight(environmentID: String, path: String, sentUpdatedAtMs: UInt64? = nil) throws -> GoatNoteOutboxEntry? {
        try backend.clearNoteOutboxInFlight(environmentID: environmentID, path: path, sentUpdatedAtMs: sentUpdatedAtMs)
    }

    /// Makes every in-flight row of a hub sendable again. Only for when none of its notes is being sent.
    @discardableResult
    public func releaseHostInFlight(environmentID: String) throws -> UInt64 {
        try backend.clearHostNoteOutboxInFlight(environmentID: environmentID)
    }

    /// Settles a row the hub accepted. Returns the row that is still waiting when it was edited during the delivery.
    public func settleDelivery(of sent: GoatNoteOutboxEntry, savedRevision: String?) throws -> GoatNoteOutboxEntry? {
        if let revision = savedRevision?.trimmingCharacters(in: .whitespacesAndNewlines), !revision.isEmpty {
            return try ack(environmentID: sent.environmentID, path: sent.path, sentUpdatedAtMs: sent.localUpdatedAtMs, newRevision: revision)
        }
        guard let live = entry(environmentID: sent.environmentID, path: sent.path) else { return nil }
        guard live.localUpdatedAtMs == sent.localUpdatedAtMs else {
            return try releaseInFlight(environmentID: sent.environmentID, path: sent.path, sentUpdatedAtMs: sent.localUpdatedAtMs)
        }
        _ = try removeNoteOutbox(environmentID: sent.environmentID, path: sent.path)
        return nil
    }

    /// Stores the hub's version next to the draft. When it cannot be stored (it can be too large), the draft goes back to
    /// waiting instead of staying in flight, and the error is passed on.
    @discardableResult
    public func recordConflict(environmentID: String, path: String, remote: GoatNoteDocument) throws -> GoatNoteOutboxEntry {
        do {
            return try markConflict(environmentID: environmentID, path: path, remote: remote)
        } catch {
            _ = try? releaseInFlight(environmentID: environmentID, path: path)
            throw error
        }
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
