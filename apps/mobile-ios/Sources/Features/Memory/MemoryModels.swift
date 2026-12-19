import Foundation

/// Maximum UTF-8 bytes allowed for a single memory entry edit (`64 KiB`, mirrors Rust `MAX_MEMORY_CONTENT_BYTES`).
public let MAX_MEMORY_CONTENT_BYTES: Int = 65_536
/// Maximum number of active queued mutations before rejecting new writes (mirrors Rust `MAX_MUTATION_QUEUE`).
public let MAX_MUTATION_QUEUE: Int = 128

/// Scope of a Memory v2 query or mutation.
public enum MemoryScope: String, Sendable, Equatable, Hashable, CaseIterable, Codable, Identifiable {
    case all = "all"
    case workspace = "workspace"
    case personal = "personal"

    public var id: String { rawValue }

    public var displayTitle: String {
        switch self {
        case .all: return "All Scopes"
        case .workspace: return "Workspace"
        case .personal: return "Personal"
        }
    }
}

/// Memory storage bucket distinguishing shared memory from bot-scoped memory.
public enum MemoryBucket: Sendable, Equatable, Hashable, Codable {
    case shared
    case bot(botId: String)

    public var isShared: Bool {
        if case .shared = self { return true }
        return false
    }

    public var botId: String? {
        if case .bot(let botId) = self { return botId }
        return nil
    }

    public var displayTitle: String {
        switch self {
        case .shared: return "Shared"
        case .bot(let botId): return botId
        }
    }
}

/// Classification of a memory entry shown in the browser.
public enum MemoryEntryKind: String, Sendable, Equatable, Hashable, CaseIterable, Codable, Identifiable {
    case fact = "fact"
    case rule = "rule"
    case preference = "preference"
    case episode = "episode"

    public var id: String { rawValue }

    public var displayTitle: String {
        switch self {
        case .fact: return "Fact"
        case .rule: return "Rule"
        case .preference: return "Preference"
        case .episode: return "Episode"
        }
    }

    public var sfSymbol: String {
        switch self {
        case .fact: return "lightbulb"
        case .rule: return "checklist"
        case .preference: return "slider.horizontal.3"
        case .episode: return "clock.arrow.circlepath"
        }
    }
}

/// One fact, rule, preference, or episode entry in the memory browser.
public struct MemoryEntry: Sendable, Equatable, Hashable, Codable, Identifiable {
    public var id: String { entryId }
    public let entryId: String
    public let environmentId: String
    public let bucket: MemoryBucket
    public let scope: MemoryScope
    public let kind: MemoryEntryKind
    public let title: String
    public let content: String
    public let tags: [String]
    public let revision: String
    public let updatedAtMs: UInt64
    public let readOnly: Bool

    public init(
        entryId: String, environmentId: String = "env-local", bucket: MemoryBucket,
        scope: MemoryScope, kind: MemoryEntryKind, title: String, content: String,
        tags: [String] = [], revision: String, updatedAtMs: UInt64, readOnly: Bool = false
    ) {
        self.entryId = entryId
        self.environmentId = environmentId
        self.bucket = bucket
        self.scope = scope
        self.kind = kind
        self.title = title
        self.content = content
        self.tags = tags
        self.revision = revision
        self.updatedAtMs = updatedAtMs
        self.readOnly = readOnly
    }

    public static let previewCatalog: [MemoryEntry] = [
        MemoryEntry(
            entryId: "mem-shared-01", bucket: .shared, scope: .workspace, kind: .rule,
            title: "Never expose secrets in lock-screen push alerts",
            content: "Default notification privacy mode must stay safe_generic on all paired iOS and Android builds.",
            tags: ["security", "mobile"], revision: "rev-001", updatedAtMs: 1_766_000_500_000, readOnly: true
        ),
        MemoryEntry(
            entryId: "mem-shared-02", bucket: .shared, scope: .personal, kind: .preference,
            title: "Prefer concise status summaries",
            content: "Report verified file paths, exact test outcomes, and any unrun checks explicitly.",
            tags: ["workflow", "style"], revision: "rev-002", updatedAtMs: 1_766_000_450_000, readOnly: false
        ),
        MemoryEntry(
            entryId: "mem-bot-01", bucket: .bot(botId: "bot-main"), scope: .workspace, kind: .fact,
            title: "Primary build host is mac-studio",
            content: "mac-studio runs Xcode 16 and handles iOS 18 simulator verification over Direct LAN.",
            tags: ["infra", "ios"], revision: "rev-003", updatedAtMs: 1_766_000_420_000, readOnly: false
        ),
        MemoryEntry(
            entryId: "mem-bot-02", bucket: .bot(botId: "bot-review"), scope: .workspace, kind: .episode,
            title: "M4-B parity audit baseline",
            content: "Verified deterministic reducer parity between Rust M1-H2 stores and mobile ViewModels.",
            tags: ["parity", "audit"], revision: "rev-004", updatedAtMs: 1_766_000_390_000, readOnly: false
        ),
    ]
}

/// Active browser filter & search query state, including honest `incomplete` scan flags.
public struct MemorySearchState: Sendable, Equatable, Hashable, Codable {
    public var bucketFilter: MemoryBucket?
    public var scope: MemoryScope
    public var kindFilter: MemoryEntryKind?
    public var query: String
    /// True when the host reported an incomplete search scan (empty results never prove absence).
    public var incomplete: Bool
    public var incompleteReason: String?

    public init(
        bucketFilter: MemoryBucket? = nil,
        scope: MemoryScope = .all,
        kindFilter: MemoryEntryKind? = nil,
        query: String = "",
        incomplete: Bool = false,
        incompleteReason: String? = nil
    ) {
        self.bucketFilter = bucketFilter
        self.scope = scope
        self.kindFilter = kindFilter
        self.query = query
        self.incomplete = incomplete
        self.incompleteReason = incompleteReason
    }
}

/// Mutation payload queued for host dispatch.
public enum MemoryMutationKind: Sendable, Equatable, Hashable, Codable {
    case edit(title: String, content: String, tags: [String])
    case delete(reason: String?)
}

/// Lifecycle state of a queued memory edit or delete mutation.
public enum MemoryMutationStatus: Sendable, Equatable, Hashable, Codable {
    case queued
    case inFlight
    case committed
    case conflict(actualRevision: String)
    case failed(reason: String)
    case cancelled

    public var isPending: Bool {
        switch self {
        case .queued, .inFlight: return true
        case .committed, .conflict, .failed, .cancelled: return false
        }
    }
}

/// Queued edit or delete mutation with immutable target identity and optimistic revision guard.
public struct PendingMemoryMutation: Sendable, Equatable, Hashable, Codable, Identifiable {
    public var id: String { mutationId }
    public let mutationId: String
    public let entryId: String
    public let targetBucket: MemoryBucket
    public let targetScope: MemoryScope
    public let expectedRevision: String
    public let kind: MemoryMutationKind
    public var status: MemoryMutationStatus
    public let queuedAtMs: UInt64

    public init(
        mutationId: String, entryId: String, targetBucket: MemoryBucket, targetScope: MemoryScope,
        expectedRevision: String, kind: MemoryMutationKind, status: MemoryMutationStatus = .queued,
        queuedAtMs: UInt64
    ) {
        self.mutationId = mutationId
        self.entryId = entryId
        self.targetBucket = targetBucket
        self.targetScope = targetScope
        self.expectedRevision = expectedRevision
        self.kind = kind
        self.status = status
        self.queuedAtMs = queuedAtMs
    }
}

/// Hydrated snapshot returned by `MemoryClientProtocol`.
public struct MemorySnapshot: Sendable, Equatable, Hashable, Codable {
    public let entries: [MemoryEntry]
    public let incomplete: Bool
    public let incompleteReason: String?
    public let pendingMutations: [PendingMemoryMutation]

    public init(
        entries: [MemoryEntry],
        incomplete: Bool = false,
        incompleteReason: String? = nil,
        pendingMutations: [PendingMemoryMutation] = []
    ) {
        self.entries = entries
        self.incomplete = incomplete
        self.incompleteReason = incompleteReason
        self.pendingMutations = pendingMutations
    }
}

/// Typed error surface for M1-H2 Memory domain operations.
public enum MemoryDomainError: Error, LocalizedError, Sendable, Equatable, Hashable {
    case notFound(entryId: String)
    case revisionMismatch(entryId: String, expectedRevision: String, actualRevision: String)
    case mutationNotFound(mutationId: String)
    case mutationQueueFull(limit: Int)
    case readOnlyEntry(entryId: String)
    case emptyContent
    case contentTooLarge(bytes: Int, max: Int)
    case invalidBotId
    case invalidMutationTransition(mutationId: String, reason: String)
    case offline

    public var errorDescription: String? {
        switch self {
        case .notFound(let entryId):
            return "Memory entry \"\(entryId)\" was not found."
        case .revisionMismatch(let entryId, let expectedRevision, let actualRevision):
            return "Memory entry \"\(entryId)\" changed remotely (expected \(expectedRevision), actual \(actualRevision))."
        case .mutationNotFound(let mutationId):
            return "Memory mutation \"\(mutationId)\" was not found."
        case .mutationQueueFull(let limit):
            return "Memory mutation queue reached capacity (\(limit)). Flush or cancel queued edits first."
        case .readOnlyEntry(let entryId):
            return "Memory entry \"\(entryId)\" is read-only and cannot be edited or deleted."
        case .emptyContent:
            return "Memory content cannot be empty."
        case .contentTooLarge(let bytes, let max):
            return "Memory content exceeds limit (\(bytes) > \(max) bytes)."
        case .invalidBotId:
            return "Invalid memory bot id: cannot be empty."
        case .invalidMutationTransition(let mutationId, let reason):
            return "Invalid transition for mutation \"\(mutationId)\": \(reason)."
        case .offline:
            return "Host is offline. Reconnect to browse or sync memory."
        }
    }
}

/// Async transport protocol for Memory v2 browsing, incomplete-scan status, and revision-checked mutations.
public protocol MemoryClientProtocol: Sendable {
    func loadSnapshot() async throws -> MemorySnapshot
    func queueEdit(entryId: String, expectedRevision: String, title: String, content: String, tags: [String], nowMs: UInt64) async throws -> PendingMemoryMutation
    func queueDelete(entryId: String, expectedRevision: String, reason: String?, nowMs: UInt64) async throws -> PendingMemoryMutation
    func cancelMutation(mutationId: String) async throws
    func commitMutation(mutationId: String, nowMs: UInt64) async throws -> MemorySnapshot
    func setIncompleteScan(_ incomplete: Bool, reason: String?) async
}

/// Deterministic in-memory actor implementing `MemoryClientProtocol` with read-only, revision, and queue guards.
public actor PreviewMemoryClient: MemoryClientProtocol {
    private var entriesById: [String: MemoryEntry]
    private var mutationsById: [String: PendingMemoryMutation] = [:]
    private var incomplete: Bool
    private var incompleteReason: String?
    private var isOffline: Bool
    private var nextMutationSeq: UInt64 = 1
    private var nextRevisionSeq: UInt64 = 100

    public init(
        entries: [MemoryEntry] = MemoryEntry.previewCatalog,
        incomplete: Bool = false,
        incompleteReason: String? = nil,
        isOffline: Bool = false
    ) {
        var map: [String: MemoryEntry] = [:]
        for entry in entries {
            map[entry.entryId] = entry
        }
        self.entriesById = map
        self.incomplete = incomplete
        self.incompleteReason = incompleteReason
        self.isOffline = isOffline
    }

    public func setOffline(_ offline: Bool) {
        isOffline = offline
    }

    public func setIncompleteScan(_ incomplete: Bool, reason: String?) async {
        self.incomplete = incomplete
        self.incompleteReason = reason
    }

    public func upsertRemoteEntry(_ entry: MemoryEntry) {
        entriesById[entry.entryId] = entry
        for (mutationId, var mutation) in mutationsById {
            if mutation.entryId == entry.entryId,
               case .queued = mutation.status,
               (mutation.expectedRevision != entry.revision
                   || mutation.targetBucket != entry.bucket
                   || mutation.targetScope != entry.scope)
            {
                mutation.status = .conflict(actualRevision: entry.revision)
                mutationsById[mutationId] = mutation
            }
        }
    }

    public func mutation(id: String) -> PendingMemoryMutation? {
        mutationsById[id]
    }

    public func loadSnapshot() async throws -> MemorySnapshot {
        if isOffline {
            throw MemoryDomainError.offline
        }
        return makeSnapshot()
    }

    public func queueEdit(
        entryId: String,
        expectedRevision: String,
        title: String,
        content: String,
        tags: [String],
        nowMs: UInt64
    ) async throws -> PendingMemoryMutation {
        if isOffline {
            throw MemoryDomainError.offline
        }
        try ensureQueueCapacity(forEntryId: entryId)
        let entry = try requireWritableMatchingRevision(entryId: entryId, expectedRevision: expectedRevision)
        if content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            throw MemoryDomainError.emptyContent
        }
        let byteCount = content.utf8.count
        if byteCount > MAX_MEMORY_CONTENT_BYTES {
            throw MemoryDomainError.contentTooLarge(bytes: byteCount, max: MAX_MEMORY_CONTENT_BYTES)
        }
        let cleanedTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let normalizedTags = normalizeTags(tags)
        return insertMutation(
            entry: entry,
            expectedRevision: expectedRevision,
            kind: .edit(title: cleanedTitle, content: content, tags: normalizedTags),
            nowMs: nowMs
        )
    }

    public func queueDelete(
        entryId: String,
        expectedRevision: String,
        reason: String?,
        nowMs: UInt64
    ) async throws -> PendingMemoryMutation {
        if isOffline {
            throw MemoryDomainError.offline
        }
        try ensureQueueCapacity(forEntryId: entryId)
        let entry = try requireWritableMatchingRevision(entryId: entryId, expectedRevision: expectedRevision)
        let cleanedReason = reason.flatMap { raw -> String? in
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : trimmed
        }
        return insertMutation(
            entry: entry,
            expectedRevision: expectedRevision,
            kind: .delete(reason: cleanedReason),
            nowMs: nowMs
        )
    }

    public func cancelMutation(mutationId: String) async throws {
        guard var mutation = mutationsById[mutationId] else {
            throw MemoryDomainError.mutationNotFound(mutationId: mutationId)
        }
        guard case .queued = mutation.status else {
            throw MemoryDomainError.invalidMutationTransition(
                mutationId: mutationId,
                reason: "only queued mutations may be cancelled"
            )
        }
        mutation.status = .cancelled
        mutationsById[mutationId] = mutation
    }

    public func commitMutation(mutationId: String, nowMs: UInt64) async throws -> MemorySnapshot {
        if isOffline {
            throw MemoryDomainError.offline
        }
        guard var mutation = mutationsById[mutationId] else {
            throw MemoryDomainError.mutationNotFound(mutationId: mutationId)
        }
        if case .committed = mutation.status {
            return makeSnapshot()
        }
        if case .conflict(let actualRevision) = mutation.status {
            throw MemoryDomainError.revisionMismatch(
                entryId: mutation.entryId,
                expectedRevision: mutation.expectedRevision,
                actualRevision: actualRevision
            )
        }
        guard mutation.status.isPending else {
            throw MemoryDomainError.invalidMutationTransition(
                mutationId: mutationId,
                reason: "only pending mutations may be committed"
            )
        }

        if let liveEntry = entriesById[mutation.entryId] {
            if liveEntry.readOnly {
                mutation.status = .failed(reason: "entry became read-only")
                mutationsById[mutationId] = mutation
                throw MemoryDomainError.readOnlyEntry(entryId: mutation.entryId)
            }
            if liveEntry.bucket != mutation.targetBucket
                || liveEntry.scope != mutation.targetScope
                || liveEntry.revision != mutation.expectedRevision
            {
                mutation.status = .conflict(actualRevision: liveEntry.revision)
                mutationsById[mutationId] = mutation
                throw MemoryDomainError.revisionMismatch(
                    entryId: mutation.entryId,
                    expectedRevision: mutation.expectedRevision,
                    actualRevision: liveEntry.revision
                )
            }
        } else if case .edit = mutation.kind {
            mutation.status = .failed(reason: "entry no longer exists")
            mutationsById[mutationId] = mutation
            throw MemoryDomainError.notFound(entryId: mutation.entryId)
        }

        switch mutation.kind {
        case .edit(let title, let content, let tags):
            if let existing = entriesById[mutation.entryId] {
                let newRev = makeNextRevision()
                entriesById[mutation.entryId] = MemoryEntry(
                    entryId: existing.entryId,
                    environmentId: existing.environmentId,
                    bucket: existing.bucket,
                    scope: existing.scope,
                    kind: existing.kind,
                    title: title.isEmpty ? existing.title : title,
                    content: content,
                    tags: tags,
                    revision: newRev,
                    updatedAtMs: nowMs,
                    readOnly: existing.readOnly
                )
            }
        case .delete:
            entriesById.removeValue(forKey: mutation.entryId)
        }

        mutation.status = .committed
        mutationsById[mutationId] = mutation
        return makeSnapshot()
    }

    // MARK: - Private Helpers

    private func makeSnapshot() -> MemorySnapshot {
        let pending = mutationsById.values
            .filter { $0.status.isPending }
            .sorted { lhs, rhs in
                if lhs.queuedAtMs != rhs.queuedAtMs {
                    return lhs.queuedAtMs < rhs.queuedAtMs
                }
                return lhs.mutationId < rhs.mutationId
            }
        return MemorySnapshot(
            entries: Array(entriesById.values),
            incomplete: incomplete,
            incompleteReason: incompleteReason,
            pendingMutations: pending
        )
    }

    private func ensureQueueCapacity(forEntryId entryId: String) throws {
        // Replacing an existing queued mutation for the same entry does not increase queue occupancy.
        let activeCount = mutationsById.values.filter {
            $0.status.isPending && !($0.entryId == entryId && $0.status == .queued)
        }.count
        if activeCount >= MAX_MUTATION_QUEUE {
            throw MemoryDomainError.mutationQueueFull(limit: MAX_MUTATION_QUEUE)
        }
    }

    private func requireWritableMatchingRevision(
        entryId: String,
        expectedRevision: String
    ) throws -> MemoryEntry {
        guard let entry = entriesById[entryId] else {
            throw MemoryDomainError.notFound(entryId: entryId)
        }
        if entry.readOnly {
            throw MemoryDomainError.readOnlyEntry(entryId: entryId)
        }
        if entry.revision != expectedRevision {
            throw MemoryDomainError.revisionMismatch(
                entryId: entryId,
                expectedRevision: expectedRevision,
                actualRevision: entry.revision
            )
        }
        return entry
    }

    private func insertMutation(
        entry: MemoryEntry,
        expectedRevision: String,
        kind: MemoryMutationKind,
        nowMs: UInt64
    ) -> PendingMemoryMutation {
        // Supersede any existing queued mutation for the same entryId to prevent duplicate mutation corruption.
        for (existingId, var existing) in mutationsById where existing.entryId == entry.entryId && existing.status == .queued {
            existing.status = .cancelled
            mutationsById[existingId] = existing
        }

        let seq = nextMutationSeq
        nextMutationSeq &+= 1
        let raw = String(seq)
        let pad = String(repeating: "0", count: max(0, 6 - raw.count))
        let mutationId = "memmut_\(pad)\(raw)"
        let mutation = PendingMemoryMutation(
            mutationId: mutationId,
            entryId: entry.entryId,
            targetBucket: entry.bucket,
            targetScope: entry.scope,
            expectedRevision: expectedRevision,
            kind: kind,
            status: .queued,
            queuedAtMs: nowMs
        )
        mutationsById[mutationId] = mutation
        return mutation
    }

    private func makeNextRevision() -> String {
        let seq = nextRevisionSeq
        nextRevisionSeq &+= 1
        let raw = String(seq)
        let pad = String(repeating: "0", count: max(0, 3 - raw.count))
        return "rev-\(pad)\(raw)"
    }

    private func normalizeTags(_ tags: [String]) -> [String] {
        var unique = Set<String>()
        for raw in tags {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if !trimmed.isEmpty {
                unique.insert(trimmed)
            }
        }
        return unique.sorted()
    }
}
