import Foundation

/// Maximum characters allowed in a note title (mirrors Rust `MAX_NOTE_TITLE_CHARS`).
public let MAX_NOTE_TITLE_CHARS: Int = 256
/// Maximum UTF-8 bytes allowed in a note body (`256 KiB`, mirrors Rust `MAX_NOTE_BODY_BYTES`).
public let MAX_NOTE_BODY_BYTES: Int = 262_144
/// Maximum characters allowed in a single normalized tag (mirrors Rust `MAX_TAG_CHARS`).
public let MAX_TAG_CHARS: Int = 64

/// Resolution strategy when a note edit conflicts with a newer remote revision.
public enum NoteConflictResolution: String, Sendable, Equatable, Hashable, CaseIterable, Codable {
    case keepLocal = "keep_local"
    case keepRemote = "keep_remote"
    case saveAsCopy = "save_as_copy"

    public var displayTitle: String {
        switch self {
        case .keepLocal: return "Keep Local"
        case .keepRemote: return "Keep Remote"
        case .saveAsCopy: return "Save as Copy"
        }
    }
}

/// Kind of entry tracked in the structured notes & artifacts catalog.
public enum NoteItemKind: String, Sendable, Equatable, Hashable, CaseIterable, Codable, Identifiable {
    case note = "note"
    case artifact = "artifact"

    public var id: String { rawValue }

    public var displayTitle: String {
        switch self {
        case .note: return "Note"
        case .artifact: return "Artifact"
        }
    }

    public var pluralTitle: String {
        switch self {
        case .note: return "Notes"
        case .artifact: return "Artifacts"
        }
    }

    public var sfSymbol: String {
        switch self {
        case .note: return "doc.text"
        case .artifact: return "shippingbox"
        }
    }
}

/// Authoritative committed note or artifact entry synced from the host.
public struct NoteRecord: Sendable, Equatable, Hashable, Codable, Identifiable {
    public var id: String { noteId }
    public let noteId: String
    public let environmentId: String
    public let kind: NoteItemKind
    public let title: String
    public let body: String
    public let tags: [String]
    public let pinned: Bool
    public let version: UInt64
    public let updatedAtMs: UInt64
    public let contentHash: String?

    public init(
        noteId: String,
        environmentId: String = "env-local",
        kind: NoteItemKind,
        title: String,
        body: String,
        tags: [String] = [],
        pinned: Bool = false,
        version: UInt64 = 1,
        updatedAtMs: UInt64,
        contentHash: String? = nil
    ) {
        self.noteId = noteId
        self.environmentId = environmentId
        self.kind = kind
        self.title = title
        self.body = body
        self.tags = tags
        self.pinned = pinned
        self.version = version
        self.updatedAtMs = updatedAtMs
        self.contentHash = contentHash
    }

    public static let previewCatalog: [NoteRecord] = [
        NoteRecord(
            noteId: "note-release-checklist", kind: .note,
            title: "GOAT 2 iOS Native Cutover Checklist",
            body: "# Cutover Gates\n\n- Verify Keychain migration under protected data gate\n- Confirm 0xdead10cc SQLite WAL quiesce\n- Check optimistic concurrency on Notes saves",
            tags: ["ios", "release", "parity"], pinned: true, version: 4,
            updatedAtMs: 1_766_000_400_000, contentHash: "sha256:9f8a21c"
        ),
        NoteRecord(
            noteId: "art-pen-topology", kind: .artifact,
            title: "Pen Relay Topology Snapshot",
            body: "## Active Routes\n\n```text\nmac-studio  -> Direct LAN (4ms)\nlidge-build -> Pen Relay (28ms)\n```\n\n> Keep fallback timeouts bounded under 3s.",
            tags: ["network", "pen"], pinned: false, version: 2,
            updatedAtMs: 1_766_000_300_000, contentHash: "sha256:4b12d0e"
        ),
        NoteRecord(
            noteId: "note-voice-brief", kind: .note,
            title: "Design Review Notes — Recessed Precision",
            body: "- Flat opaque cards with 1pt hairline borders\n- Neutral ink primary controls\n- Semantic hue reserved strictly for warnings, danger, and status",
            tags: ["design", "ios"], pinned: false, version: 1,
            updatedAtMs: 1_766_000_200_000, contentHash: "sha256:77c10ab"
        ),
    ]
}

/// Uncommitted local draft editing a note from a specific `baseVersion`.
public struct NoteDraft: Sendable, Equatable, Hashable, Codable, Identifiable {
    public var id: String { noteId }
    public let noteId: String
    public let baseVersion: UInt64
    public var title: String
    public var body: String
    public var tags: [String]
    public var updatedAtMs: UInt64
    public var dirty: Bool

    public init(
        noteId: String,
        baseVersion: UInt64,
        title: String,
        body: String,
        tags: [String],
        updatedAtMs: UInt64,
        dirty: Bool
    ) {
        self.noteId = noteId
        self.baseVersion = baseVersion
        self.title = title
        self.body = body
        self.tags = tags
        self.updatedAtMs = updatedAtMs
        self.dirty = dirty
    }
}

/// Detected conflict between a dirty local draft and a newer remote revision.
public struct NoteConflict: Sendable, Equatable, Hashable, Codable, Identifiable {
    public var id: String { noteId }
    public let noteId: String
    public let baseVersion: UInt64
    public let remoteVersion: UInt64
    public var localTitle: String
    public var localBody: String
    public var localTags: [String]
    public let remoteTitle: String
    public let remoteBody: String
    public let remoteTags: [String]

    public init(
        noteId: String,
        baseVersion: UInt64,
        remoteVersion: UInt64,
        localTitle: String,
        localBody: String,
        localTags: [String],
        remoteTitle: String,
        remoteBody: String,
        remoteTags: [String]
    ) {
        self.noteId = noteId
        self.baseVersion = baseVersion
        self.remoteVersion = remoteVersion
        self.localTitle = localTitle
        self.localBody = localBody
        self.localTags = localTags
        self.remoteTitle = remoteTitle
        self.remoteBody = remoteBody
        self.remoteTags = remoteTags
    }
}

/// Deterministic catalog search & tag filter criteria.
public struct NoteFilter: Sendable, Equatable, Hashable, Codable {
    public var query: String
    public var requiredTags: [String]
    public var kind: NoteItemKind?
    public var pinnedOnly: Bool

    public init(
        query: String = "",
        requiredTags: [String] = [],
        kind: NoteItemKind? = nil,
        pinnedOnly: Bool = false
    ) {
        self.query = query
        self.requiredTags = requiredTags
        self.kind = kind
        self.pinnedOnly = pinnedOnly
    }
}

/// Outcome of resolving an active note conflict.
public struct NoteConflictOutcome: Sendable, Equatable, Hashable, Codable {
    public let noteId: String
    public let resolution: NoteConflictResolution
    public let updatedRecord: NoteRecord?
    public let createdCopy: NoteRecord?
    public let copyTitle: String?

    public init(
        noteId: String,
        resolution: NoteConflictResolution,
        updatedRecord: NoteRecord? = nil,
        createdCopy: NoteRecord? = nil,
        copyTitle: String? = nil
    ) {
        self.noteId = noteId
        self.resolution = resolution
        self.updatedRecord = updatedRecord
        self.createdCopy = createdCopy
        self.copyTitle = copyTitle
    }
}

/// Typed error surface for M1-H2 Notes domain operations.
public enum NotesDomainError: Error, LocalizedError, Sendable, Equatable, Hashable {
    case revisionConflict(noteId: String, expectedVersion: UInt64, actualVersion: UInt64)
    case emptyTitle
    case titleTooLong(actual: Int, limit: Int)
    case contentTooLarge(bytes: Int, max: Int)
    case invalidTag(tag: String)
    case notFound(noteId: String)
    case conflictNotActive(noteId: String)
    case offline

    public var errorDescription: String? {
        switch self {
        case .revisionConflict(let noteId, let expectedVersion, let actualVersion):
            return "Note \"\(noteId)\" changed remotely (expected v\(expectedVersion), remote is v\(actualVersion))."
        case .emptyTitle:
            return "Note title cannot be empty."
        case .titleTooLong(let actual, let limit):
            return "Note title exceeds limit (\(actual) > \(limit) characters)."
        case .contentTooLarge(let bytes, let max):
            return "Note body exceeds limit (\(bytes) > \(max) bytes)."
        case .invalidTag(let tag):
            return "Invalid note tag \"\(tag)\". Tags cannot be empty, exceed \(MAX_TAG_CHARS) chars, or contain spaces."
        case .notFound(let noteId):
            return "Note \"\(noteId)\" was not found."
        case .conflictNotActive(let noteId):
            return "Note \"\(noteId)\" has no active conflict."
        case .offline:
            return "Host is offline. Reconnect to load or save notes."
        }
    }
}

/// Pure validation & normalization helpers matching Rust `goat2-client-core::domains::notes::store`.
public enum NotesValidation {
    public static func validateTitleAndBody(title: String, body: String) throws {
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            throw NotesDomainError.emptyTitle
        }
        let scalarCount = trimmed.unicodeScalars.count
        if scalarCount > MAX_NOTE_TITLE_CHARS {
            throw NotesDomainError.titleTooLong(actual: scalarCount, limit: MAX_NOTE_TITLE_CHARS)
        }
        let byteCount = body.utf8.count
        if byteCount > MAX_NOTE_BODY_BYTES {
            throw NotesDomainError.contentTooLarge(bytes: byteCount, max: MAX_NOTE_BODY_BYTES)
        }
    }

    public static func validateAndNormalizeTags(_ tags: [String]) throws -> [String] {
        var unique = Set<String>()
        for raw in tags {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            guard isValidNormalizedTag(trimmed) else {
                throw NotesDomainError.invalidTag(tag: raw)
            }
            unique.insert(trimmed)
        }
        return unique.sorted()
    }

    public static func normalizeTagsLossy(_ tags: [String]) -> [String] {
        var unique = Set<String>()
        for raw in tags {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if isValidNormalizedTag(trimmed) {
                unique.insert(trimmed)
            }
        }
        return unique.sorted()
    }

    private static func isValidNormalizedTag(_ trimmed: String) -> Bool {
        guard !trimmed.isEmpty, trimmed.unicodeScalars.count <= MAX_TAG_CHARS else { return false }
        return !trimmed.unicodeScalars.contains { scalar in
            CharacterSet.whitespacesAndNewlines.contains(scalar)
                || CharacterSet.controlCharacters.contains(scalar)
        }
    }

    public static func makeCopyTitle(_ original: String) -> String {
        let suffix = " (Copy)"
        let trimmed = original.trimmingCharacters(in: .whitespacesAndNewlines)
        let maxBase = max(0, MAX_NOTE_TITLE_CHARS - suffix.unicodeScalars.count)
        let base = String(trimmed.unicodeScalars.prefix(maxBase))
        return "\(base)\(suffix)"
    }
}

/// Async transport protocol for Notes catalog loading, optimistic-concurrency saves, and conflict resolution.
public protocol NotesClientProtocol: Sendable {
    func loadCatalog() async throws -> [NoteRecord]
    func createNote(
        kind: NoteItemKind,
        title: String,
        body: String,
        tags: [String],
        nowMs: UInt64
    ) async throws -> NoteRecord
    func saveNote(
        noteId: String,
        expectedVersion: UInt64,
        title: String,
        body: String,
        tags: [String],
        nowMs: UInt64
    ) async throws -> NoteRecord
    func upsertRemoteNote(_ record: NoteRecord) async throws -> NoteRecord
    func resolveConflict(
        noteId: String,
        strategy: NoteConflictResolution,
        localTitle: String,
        localBody: String,
        localTags: [String],
        nowMs: UInt64
    ) async throws -> NoteConflictOutcome
    func resolveConflict(
        noteId: String,
        strategy: NoteConflictResolution,
        localTitle: String,
        localBody: String,
        localTags: [String],
        expectedRemoteVersion: UInt64?,
        nowMs: UInt64
    ) async throws -> NoteConflictOutcome
    func deleteNote(noteId: String) async throws
    func deleteNote(noteId: String, expectedVersion: UInt64?) async throws
    func recordRemoteConflict(_ conflict: NoteConflict) async
}

public extension NotesClientProtocol {
    func deleteNote(noteId: String, expectedVersion: UInt64?) async throws {
        if let expectedVersion {
            // Fail closed: legacy clients without an atomic version-checked delete cannot safely
            // prevent deleting a newer remote revision written concurrently during deletion.
            throw NotesDomainError.revisionConflict(
                noteId: noteId,
                expectedVersion: expectedVersion,
                actualVersion: expectedVersion
            )
        }
        try await deleteNote(noteId: noteId)
    }

    func recordRemoteConflict(_ conflict: NoteConflict) async {}

    func resolveConflict(
        noteId: String,
        strategy: NoteConflictResolution,
        localTitle: String,
        localBody: String,
        localTags: [String],
        expectedRemoteVersion: UInt64?,
        nowMs: UInt64
    ) async throws -> NoteConflictOutcome {
        if let expectedRemoteVersion {
            // Fail closed: legacy conformers that do not implement atomic expectedRemoteVersion conflict checks
            // must not silently drop expectedRemoteVersion and overwrite an unseen remote revision.
            throw NotesDomainError.revisionConflict(
                noteId: noteId,
                expectedVersion: expectedRemoteVersion,
                actualVersion: expectedRemoteVersion
            )
        }
        return try await resolveConflict(
            noteId: noteId,
            strategy: strategy,
            localTitle: localTitle,
            localBody: localBody,
            localTags: localTags,
            nowMs: nowMs
        )
    }
}

/// Deterministic in-memory actor implementing `NotesClientProtocol` with `expected_version` conflict detection.
public actor PreviewNotesClient: NotesClientProtocol {
    private var recordsById: [String: NoteRecord]
    private var conflictsById: [String: NoteConflict] = [:]
    private var isOffline: Bool
    private var nextSequence: UInt64 = 1

    public init(
        records: [NoteRecord] = NoteRecord.previewCatalog,
        isOffline: Bool = false
    ) {
        var map: [String: NoteRecord] = [:]
        for record in records {
            let normalized = Self.normalizedRecord(record)
            map[normalized.noteId] = normalized
        }
        self.recordsById = map
        self.isOffline = isOffline
    }

    public func setOffline(_ offline: Bool) {
        isOffline = offline
    }

    public func activeConflict(for noteId: String) -> NoteConflict? {
        conflictsById[noteId]
    }

    public func loadCatalog() async throws -> [NoteRecord] {
        if isOffline {
            throw NotesDomainError.offline
        }
        return Array(recordsById.values)
    }

    public func createNote(
        kind: NoteItemKind,
        title: String,
        body: String,
        tags: [String],
        nowMs: UInt64
    ) async throws -> NoteRecord {
        if isOffline {
            throw NotesDomainError.offline
        }
        try NotesValidation.validateTitleAndBody(title: title, body: body)
        let normalizedTags = try NotesValidation.validateAndNormalizeTags(tags)
        let noteId = makeNextId(prefix: kind == .artifact ? "art" : "note")
        let record = NoteRecord(
            noteId: noteId,
            environmentId: "env-local",
            kind: kind,
            title: title.trimmingCharacters(in: .whitespacesAndNewlines),
            body: body,
            tags: normalizedTags,
            pinned: false,
            version: 1,
            updatedAtMs: nowMs,
            contentHash: nil
        )
        recordsById[noteId] = record
        return record
    }

    public func saveNote(
        noteId: String,
        expectedVersion: UInt64,
        title: String,
        body: String,
        tags: [String],
        nowMs: UInt64
    ) async throws -> NoteRecord {
        if isOffline {
            throw NotesDomainError.offline
        }
        guard let existing = recordsById[noteId] else {
            throw NotesDomainError.notFound(noteId: noteId)
        }
        if existing.version != expectedVersion {
            // Do NOT silently register unseen remote revisions into conflictsById here:
            // require the caller/UI to fetch, display, and explicitly record the conflict before resolving.
            throw NotesDomainError.revisionConflict(
                noteId: noteId,
                expectedVersion: expectedVersion,
                actualVersion: existing.version
            )
        }
        try NotesValidation.validateTitleAndBody(title: title, body: body)
        let normalizedTags = try NotesValidation.validateAndNormalizeTags(tags)
        let updated = NoteRecord(
            noteId: existing.noteId,
            environmentId: existing.environmentId,
            kind: existing.kind,
            title: title.trimmingCharacters(in: .whitespacesAndNewlines),
            body: body,
            tags: normalizedTags,
            pinned: existing.pinned,
            version: existing.version + 1,
            updatedAtMs: nowMs,
            contentHash: existing.contentHash
        )
        recordsById[noteId] = updated
        conflictsById.removeValue(forKey: noteId)
        return updated
    }

    public func upsertRemoteNote(_ record: NoteRecord) async throws -> NoteRecord {
        let normalized = Self.normalizedRecord(record)
        recordsById[normalized.noteId] = normalized
        return normalized
    }

    public func recordRemoteConflict(_ conflict: NoteConflict) async {
        conflictsById[conflict.noteId] = conflict
    }

    public func resolveConflict(
        noteId: String,
        strategy: NoteConflictResolution,
        localTitle: String,
        localBody: String,
        localTags: [String],
        nowMs: UInt64
    ) async throws -> NoteConflictOutcome {
        try await resolveConflict(
            noteId: noteId,
            strategy: strategy,
            localTitle: localTitle,
            localBody: localBody,
            localTags: localTags,
            expectedRemoteVersion: nil,
            nowMs: nowMs
        )
    }

    public func resolveConflict(
        noteId: String,
        strategy: NoteConflictResolution,
        localTitle: String,
        localBody: String,
        localTags: [String],
        expectedRemoteVersion: UInt64?,
        nowMs: UInt64
    ) async throws -> NoteConflictOutcome {
        if isOffline {
            throw NotesDomainError.offline
        }
        guard let conflict = conflictsById[noteId] else {
            throw NotesDomainError.conflictNotActive(noteId: noteId)
        }
        guard let remote = recordsById[noteId] else {
            conflictsById.removeValue(forKey: noteId)
            throw NotesDomainError.notFound(noteId: noteId)
        }
        let requiredVersion = expectedRemoteVersion ?? conflict.remoteVersion
        if remote.version != requiredVersion || remote.version > conflict.remoteVersion {
            // Atomically bind resolution to the displayed revision; never overwrite an unseen remote revision.
            throw NotesDomainError.revisionConflict(
                noteId: noteId,
                expectedVersion: requiredVersion,
                actualVersion: remote.version
            )
        }

        switch strategy {
        case .keepLocal:
            try NotesValidation.validateTitleAndBody(title: localTitle, body: localBody)
            let normalizedTags = try NotesValidation.validateAndNormalizeTags(localTags)
            let overwritten = NoteRecord(
                noteId: remote.noteId,
                environmentId: remote.environmentId,
                kind: remote.kind,
                title: localTitle.trimmingCharacters(in: .whitespacesAndNewlines),
                body: localBody,
                tags: normalizedTags,
                pinned: remote.pinned,
                version: max(remote.version, conflict.remoteVersion) + 1,
                updatedAtMs: nowMs,
                contentHash: remote.contentHash
            )
            recordsById[noteId] = overwritten
            conflictsById.removeValue(forKey: noteId)
            return NoteConflictOutcome(
                noteId: noteId,
                resolution: .keepLocal,
                updatedRecord: overwritten,
                createdCopy: nil,
                copyTitle: nil
            )

        case .keepRemote:
            conflictsById.removeValue(forKey: noteId)
            return NoteConflictOutcome(
                noteId: noteId,
                resolution: .keepRemote,
                updatedRecord: remote,
                createdCopy: nil,
                copyTitle: nil
            )

        case .saveAsCopy:
            try NotesValidation.validateTitleAndBody(title: localTitle, body: localBody)
            let normalizedTags = try NotesValidation.validateAndNormalizeTags(localTags)
            let copyTitle = NotesValidation.makeCopyTitle(localTitle)
            let copyId = makeNextId(prefix: "\(noteId)-copy")
            let copyRecord = NoteRecord(
                noteId: copyId,
                environmentId: remote.environmentId,
                kind: remote.kind,
                title: copyTitle,
                body: localBody,
                tags: normalizedTags,
                pinned: false,
                version: 1,
                updatedAtMs: nowMs,
                contentHash: nil
            )
            recordsById[copyId] = copyRecord
            conflictsById.removeValue(forKey: noteId)
            return NoteConflictOutcome(
                noteId: noteId,
                resolution: .saveAsCopy,
                updatedRecord: remote,
                createdCopy: copyRecord,
                copyTitle: copyTitle
            )
        }
    }

    public func deleteNote(noteId: String) async throws {
        try await deleteNote(noteId: noteId, expectedVersion: nil)
    }

    public func deleteNote(noteId: String, expectedVersion: UInt64?) async throws {
        if isOffline {
            throw NotesDomainError.offline
        }
        guard let existing = recordsById[noteId] else {
            throw NotesDomainError.notFound(noteId: noteId)
        }
        if let expectedVersion, existing.version != expectedVersion {
            throw NotesDomainError.revisionConflict(
                noteId: noteId,
                expectedVersion: expectedVersion,
                actualVersion: existing.version
            )
        }
        recordsById.removeValue(forKey: noteId)
        conflictsById.removeValue(forKey: noteId)
    }

    private func makeNextId(prefix: String) -> String {
        let seq = nextSequence
        nextSequence &+= 1
        let raw = String(seq)
        let pad = String(repeating: "0", count: max(0, 4 - raw.count))
        return "\(prefix)-\(pad)\(raw)"
    }

    private static func normalizedRecord(_ record: NoteRecord) -> NoteRecord {
        NoteRecord(
            noteId: record.noteId,
            environmentId: record.environmentId,
            kind: record.kind,
            title: record.title,
            body: record.body,
            tags: NotesValidation.normalizeTagsLossy(record.tags),
            pinned: record.pinned,
            version: record.version,
            updatedAtMs: record.updatedAtMs,
            contentHash: record.contentHash
        )
    }
}
