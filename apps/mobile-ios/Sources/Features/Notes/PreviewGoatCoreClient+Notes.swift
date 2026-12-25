import Foundation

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
    public var offersNotes: Bool { true }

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
        return GoatNoteFeedSnapshot(notes: rows, truncated: false, canEdit: true, canStartWork: demoMode == nil)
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
            if let existing = map[path] {
                if baseRevision == nil {
                    // P2-2 (`NotesWriteInput`): `baseRevision == nil` creates only and refuses if path exists.
                    return .conflict(current: existing)
                }
                if let expected = baseRevision,
                   let currentRev = existing.revision, currentRev != expected {
                    return .conflict(current: existing)
                }
            }
            let rev = "rev-\(notesBacking.nextRev)"
            notesBacking.nextRev += 1
            let saved = GoatNoteDocument(
                environmentID: environmentID,
                path: path,
                title: GoatNoteDocument.defaultTitle(forPath: path),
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

    public func updateNote(environmentID: String, path: String, pinned: Bool?) async throws -> GoatNoteDocument {
        if let forcedError { throw forcedError }
        return try notesBacking.lock.withLock {
            var map = notesBacking.ensureSeeded(environmentID: environmentID)
            guard let existing = map[path] else {
                throw GoatCoreError.rpcFailure(message: "Note '\(path)' was not found.")
            }
            let updated = GoatNoteDocument(
                environmentID: existing.environmentID,
                path: existing.path,
                title: existing.title,
                body: existing.body,
                status: existing.status,
                pinned: pinned ?? existing.pinned,
                revision: existing.revision,
                updatedAt: existing.updatedAt
            )
            map[path] = updated
            notesBacking.notesByEnv[environmentID] = map
            return updated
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
