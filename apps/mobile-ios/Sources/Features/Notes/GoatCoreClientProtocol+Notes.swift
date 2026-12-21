import Foundation

// MARK: - Notes Models

public enum GoatNoteStatus: String, Sendable, Equatable, Hashable, CaseIterable {
    case idea
    case doing
    case done

    public var label: String {
        localizedLabel()
    }

    public func localizedLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        NotesL10n.statusLabel(self, locale: locale)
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

    public static func defaultTitle(forPath path: String) -> String {
        let last = path.split(separator: "/").last.map(String.init) ?? path
        return last.hasSuffix(".md") ? String(last.dropLast(3)) : last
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
        let title = (root["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? defaultTitle(forPath: path)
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

/// Fine-grained Notes hub access classification so a connected hub with valid `orchestration:operate`
/// scopes (e.g. paired via `create_phone_invite`) never shows a false "This connection has read-only access."
/// banner while probing, offline, or talking to a host that exposes read-only `~/.goat/notes` listing.
public enum NotesHubAccessState: Sendable, Equatable, Hashable {
    case editable
    case checking
    case hostUnsupported
    case connectionReadOnly
    case offline
}

public struct GoatNoteFeedSnapshot: Sendable, Equatable {
    public let notes: [NotesListRow]
    public let truncated: Bool
    public let canEdit: Bool
    public let canStartWork: Bool
    public let accessState: NotesHubAccessState

    public init(
        notes: [NotesListRow],
        truncated: Bool = false,
        canEdit: Bool = false,
        canStartWork: Bool = false,
        accessState: NotesHubAccessState? = nil
    ) {
        self.notes = notes
        self.truncated = truncated
        self.canEdit = canEdit
        self.canStartWork = canStartWork
        self.accessState = accessState ?? (canEdit ? .editable : (canStartWork ? .hostUnsupported : .connectionReadOnly))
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

// MARK: - Protocol Contract

public protocol GoatCoreNotesCalling: Sendable {
    /// Whether this client can author/save notes on a connected hub (never resolves deferred clients synchronously).
    var canEditNotes: Bool { get }
    /// Per-hub note writability check (`P0-2`: prevents a writable hub from leaking edit controls onto a read-only hub).
    func canEditNotes(environmentID: String) -> Bool
    /// Per-hub note access classification distinguishing checking / host-unsupported / connection-read-only / offline.
    func notesAccessState(environmentID: String) -> NotesHubAccessState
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
    func updateNote(environmentID: String, path: String, pinned: Bool?) async throws -> GoatNoteDocument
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
    func canEditNotes(environmentID: String) -> Bool {
        _ = environmentID
        return canEditNotes
    }
    func notesAccessState(environmentID: String) -> NotesHubAccessState {
        canEditNotes(environmentID: environmentID) ? .editable : .connectionReadOnly
    }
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

    func updateNote(environmentID: String, path: String, pinned: Bool?) async throws -> GoatNoteDocument {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateNote(\(environmentID), \(path))")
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

// MARK: - Unified Cutover & Deferred Client Forwarding

extension GoatCoreClientForwarding {
    public var canEditNotes: Bool { readyForwardingTarget?.canEditNotes ?? false }

    public func canEditNotes(environmentID: String) -> Bool {
        readyForwardingTarget?.canEditNotes(environmentID: environmentID) ?? false
    }

    public func notesAccessState(environmentID: String) -> NotesHubAccessState {
        readyForwardingTarget?.notesAccessState(environmentID: environmentID) ?? .checking
    }

    public var notesOutboxBackend: (any GoatNotesOutboxBackend)? { readyForwardingTarget?.notesOutboxBackend }

    public var allowsEphemeralNotesOutboxFallback: Bool {
        readyForwardingTarget?.allowsEphemeralNotesOutboxFallback ?? false
    }

    public func isNotesEnvironmentRevoked(environmentID: String) throws -> Bool {
        guard let ready = readyForwardingTarget else { return false }
        return try ready.isNotesEnvironmentRevoked(environmentID: environmentID)
    }

    public func loadNotesFeed(environmentID: String) async throws -> GoatNoteFeedSnapshot {
        try await forwardingTarget(operation: "loading notes").loadNotesFeed(environmentID: environmentID)
    }

    public func readNote(environmentID: String, path: String) async throws -> GoatNoteDocument {
        try await forwardingTarget(operation: "reading note").readNote(environmentID: environmentID, path: path)
    }

    public func writeNote(
        environmentID: String,
        path: String,
        body: String,
        status: GoatNoteStatus,
        baseRevision: String?
    ) async throws -> GoatNoteWriteOutcome {
        try await forwardingTarget(operation: "saving note").writeNote(
            environmentID: environmentID,
            path: path,
            body: body,
            status: status,
            baseRevision: baseRevision
        )
    }

    public func updateNote(environmentID: String, path: String, pinned: Bool?) async throws -> GoatNoteDocument {
        try await forwardingTarget(operation: "updating note").updateNote(
            environmentID: environmentID,
            path: path,
            pinned: pinned
        )
    }

    public func deleteNote(environmentID: String, path: String, baseRevision: String?) async throws {
        try await forwardingTarget(operation: "deleting note").deleteNote(
            environmentID: environmentID,
            path: path,
            baseRevision: baseRevision
        )
    }

    public func loadNoteWorkTargets(environmentID: String) async throws -> GoatNoteWorkTargetsSnapshot {
        try await forwardingTarget(operation: "loading note work targets").loadNoteWorkTargets(environmentID: environmentID)
    }

    public func startWorkFromNote(
        environmentID: String,
        path: String,
        targetEnvironmentID: String,
        projectID: String,
        modelID: String?,
        clientRequestID: String
    ) async throws -> GoatThreadRef {
        try await forwardingTarget(operation: "starting work from note").startWorkFromNote(
            environmentID: environmentID,
            path: path,
            targetEnvironmentID: targetEnvironmentID,
            projectID: projectID,
            modelID: modelID,
            clientRequestID: clientRequestID
        )
    }
}
