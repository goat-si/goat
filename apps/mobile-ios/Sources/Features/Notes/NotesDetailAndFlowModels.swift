import Foundation
import Observation

// MARK: - Line Diff (RN `diffNoteLines` parity)

public struct NoteDiffLine: Identifiable, Sendable, Equatable, Hashable {
    public enum Kind: Sendable, Equatable, Hashable {
        case context
        case added
        case removed
    }

    public let id: Int
    public let kind: Kind
    public let text: String

    public init(id: Int, kind: Kind, text: String) {
        self.id = id
        self.kind = kind
        self.text = text
    }
}

public struct NoteConflictDiff: Sendable, Equatable {
    public let phone: [NoteDiffLine]
    public let hub: [NoteDiffLine]
    public let wholeBlock: Bool

    public init(phone: [NoteDiffLine], hub: [NoteDiffLine], wholeBlock: Bool) {
        self.phone = phone
        self.hub = hub
        self.wholeBlock = wholeBlock
    }

    private static let maxLcsLines = 400

    public static func diff(phone phoneBody: String, hub hubBody: String) -> NoteConflictDiff {
        let phoneLines = splitLines(phoneBody)
        let hubLines = splitLines(hubBody)
        if phoneLines.count > maxLcsLines || hubLines.count > maxLcsLines {
            return NoteConflictDiff(
                phone: phoneLines.enumerated().map { NoteDiffLine(id: $0.offset, kind: .added, text: $0.element) },
                hub: hubLines.enumerated().map { NoteDiffLine(id: $0.offset, kind: .removed, text: $0.element) },
                wholeBlock: true
            )
        }
        // Classic LCS table matching RN `diffNoteLines`.
        let n = hubLines.count
        let m = phoneLines.count
        var dp = Array(repeating: Array(repeating: 0, count: m + 1), count: n + 1)
        if n > 0 && m > 0 {
            for i in stride(from: n - 1, through: 0, by: -1) {
                for j in stride(from: m - 1, through: 0, by: -1) {
                    if hubLines[i] == phoneLines[j] {
                        dp[i][j] = dp[i + 1][j + 1] + 1
                    } else {
                        dp[i][j] = max(dp[i + 1][j], dp[i][j + 1])
                    }
                }
            }
        }
        var phoneOut: [NoteDiffLine] = []
        var hubOut: [NoteDiffLine] = []
        var i = 0
        var j = 0
        while i < n && j < m {
            if hubLines[i] == phoneLines[j] {
                hubOut.append(NoteDiffLine(id: hubOut.count, kind: .context, text: hubLines[i]))
                phoneOut.append(NoteDiffLine(id: phoneOut.count, kind: .context, text: phoneLines[j]))
                i += 1
                j += 1
            } else if dp[i + 1][j] >= dp[i][j + 1] {
                hubOut.append(NoteDiffLine(id: hubOut.count, kind: .removed, text: hubLines[i]))
                i += 1
            } else {
                phoneOut.append(NoteDiffLine(id: phoneOut.count, kind: .added, text: phoneLines[j]))
                j += 1
            }
        }
        while i < n {
            hubOut.append(NoteDiffLine(id: hubOut.count, kind: .removed, text: hubLines[i]))
            i += 1
        }
        while j < m {
            phoneOut.append(NoteDiffLine(id: phoneOut.count, kind: .added, text: phoneLines[j]))
            j += 1
        }
        return NoteConflictDiff(phone: phoneOut, hub: hubOut, wholeBlock: false)
    }

    private static func splitLines(_ body: String) -> [String] {
        guard !body.isEmpty else { return [] }
        return body.replacingOccurrences(of: "\r\n", with: "\n")
            .split(separator: "\n", omittingEmptySubsequences: false)
            .map(String.init)
    }
}

// MARK: - Note Detail View Model (Reader / Editor)

@Observable
@MainActor
public final class NoteDetailViewModel {
    public let environmentID: String
    public let path: String
    public private(set) var canEdit: Bool
    private let client: any GoatCoreClientProtocol
    private let outbox: GoatNotesOutboxStore

    public var title: String
    public var body: String = ""
    public var status: GoatNoteStatus = .idea
    public var revision: String?
    public var isEditing: Bool = false
    public var isLoading: Bool = false
    public var isSaving: Bool = false
    public var isDeleting: Bool = false
    public var errorMessage: String?
    public var conflictCurrent: GoatNoteDocument?
    public var hasLoaded: Bool = false

    private var savedBody: String = ""
    private var savedStatus: GoatNoteStatus = .idea
    private var loadGeneration: UInt64 = 0
    private var mutationGeneration: UInt64 = 0

    public init(
        environmentID: String,
        path: String,
        client: any GoatCoreClientProtocol,
        outbox: GoatNotesOutboxStore? = nil,
        startEditing: Bool = false
    ) {
        self.environmentID = environmentID
        self.path = path
        self.client = client
        let resolvedOutbox = outbox ?? GoatNotesOutboxStore.forClient(client)
        self.outbox = resolvedOutbox
        self.canEdit = client.canEditNotes(environmentID: environmentID)
        let last = path.split(separator: "/").last.map(String.init) ?? path
        self.title = last.hasSuffix(".md") ? String(last.dropLast(3)) : last
        self.isEditing = startEditing && self.canEdit
        if let draft = resolvedOutbox.entry(environmentID: environmentID, path: path) {
            if let draftTitle = draft.title, !draftTitle.isEmpty { self.title = draftTitle }
            self.body = draft.body
            self.status = draft.status
            self.revision = draft.baseRevision
            self.conflictCurrent = draft.conflictCurrent
            self.errorMessage = draft.lastError
            self.savedBody = draft.body
            self.savedStatus = draft.status
            self.hasLoaded = true
        }
    }

    public var isDirty: Bool {
        body != savedBody || status != savedStatus
    }

    public var hasConflict: Bool {
        conflictCurrent != nil
    }

    public func load() async {
        // S1-P0-6: Never let a load race an active save or delete.
        guard !isSaving, !isDeleting else { return }
        loadGeneration &+= 1
        let generation = loadGeneration
        let mutationGen = mutationGeneration
        isLoading = true
        errorMessage = nil
        defer {
            if generation == loadGeneration {
                isLoading = false
            }
        }
        if let draft = outbox.entry(environmentID: environmentID, path: path) {
            guard generation == loadGeneration, mutationGen == mutationGeneration, !isSaving, !isDeleting else { return }
            canEdit = client.canEditNotes(environmentID: environmentID)
            if !canEdit { isEditing = false }
            if let draftTitle = draft.title, !draftTitle.isEmpty { title = draftTitle }
            if !(isEditing && isDirty) {
                body = draft.body
                status = draft.status
            }
            revision = draft.baseRevision
            conflictCurrent = draft.conflictCurrent
            errorMessage = draft.lastError
            savedBody = draft.body
            savedStatus = draft.status
            hasLoaded = true
            return
        }
        do {
            let doc = try await client.readNote(environmentID: environmentID, path: path)
            guard generation == loadGeneration, mutationGen == mutationGeneration, !isSaving, !isDeleting else { return }
            canEdit = client.canEditNotes(environmentID: environmentID)
            if !canEdit { isEditing = false }
            title = doc.title
            revision = doc.revision
            savedBody = doc.body
            savedStatus = doc.status
            conflictCurrent = nil
            if !(isEditing && isDirty) {
                body = doc.body
                status = doc.status
            }
            hasLoaded = true
        } catch {
            guard generation == loadGeneration, mutationGen == mutationGeneration, !isSaving, !isDeleting else { return }
            canEdit = client.canEditNotes(environmentID: environmentID)
            if !canEdit { isEditing = false }
            // If this is a brand-new note being drafted, let the user author it cleanly;
            // otherwise surface the real host error honestly.
            if !isEditing {
                errorMessage = error.localizedDescription
            }
            hasLoaded = true
        }
    }

    @discardableResult
    public func save() async -> Bool {
        guard canEdit, !isSaving, !isDeleting else { return false }
        mutationGeneration &+= 1
        isSaving = true
        errorMessage = nil
        defer { isSaving = false }
        let draftTitle = title
        let draftBody = body
        let draftStatus = status
        let draftRevision = revision
        let existingEntry = outbox.entry(environmentID: environmentID, path: path)
        let draftTags = existingEntry?.tags ?? []
        let inFlightEntry: GoatNoteOutboxEntry
        do {
            let clientRevoked = (try? client.isNotesEnvironmentRevoked(environmentID: environmentID)) == true
            let outboxRevoked = try outbox.isRevokedEnv(environmentID: environmentID)
            if clientRevoked || outboxRevoked {
                errorMessage = NotesL10n.revokedEditError()
                return false
            }
            if let existing = existingEntry {
                if existing.isConflict {
                    conflictCurrent = existing.conflictCurrent
                    errorMessage = NotesL10n.unresolvedConflictSaveError()
                    return false
                }
                if existing.inFlight {
                    // Recover stale in-flight flag left behind by an interrupted save attempt.
                    _ = try outbox.removeNoteOutbox(environmentID: environmentID, path: path)
                }
            }
            _ = try outbox.enqueue(
                environmentID: environmentID,
                path: path,
                title: draftTitle,
                body: draftBody,
                status: draftStatus,
                tags: draftTags,
                baseRevision: draftRevision
            )
            inFlightEntry = try outbox.markInFlight(environmentID: environmentID, path: path)
        } catch {
            errorMessage = error.localizedDescription
            return false
        }

        do {
            let outcome = try await client.writeNote(
                environmentID: environmentID,
                path: path,
                body: inFlightEntry.body,
                status: inFlightEntry.status,
                baseRevision: inFlightEntry.baseRevision
            )
            switch outcome {
            case .saved(let doc):
                let trimmedRev = doc.revision?.trimmingCharacters(in: .whitespacesAndNewlines)
                let remaining: GoatNoteOutboxEntry?
                do {
                    if let realRev = trimmedRev, !realRev.isEmpty {
                        remaining = try outbox.ack(
                            environmentID: environmentID,
                            path: path,
                            sentUpdatedAtMs: inFlightEntry.localUpdatedAtMs,
                            newRevision: realRev
                        )
                    } else {
                        let live = outbox.entry(environmentID: environmentID, path: path)
                        if live == nil || live?.localUpdatedAtMs == inFlightEntry.localUpdatedAtMs {
                            _ = try outbox.removeNoteOutbox(environmentID: environmentID, path: path)
                            remaining = nil
                        } else {
                            remaining = live
                        }
                    }
                } catch {
                    errorMessage = error.localizedDescription
                    return false
                }
                title = doc.title
                revision = doc.revision
                conflictCurrent = nil
                savedBody = doc.body
                savedStatus = doc.status
                // S1-P0-6: Fence against in-flight typing while `writeNote` was awaiting!
                let userEditedDuringSave = (body != draftBody || status != draftStatus)
                if userEditedDuringSave {
                    // Keep the user's live edits & keep the editor open so newer keystrokes are never wiped.
                    isEditing = true
                } else if let remaining {
                    body = remaining.body
                    status = remaining.status
                } else {
                    body = doc.body
                    status = doc.status
                    isEditing = false
                }
                return true
            case .conflict(let current):
                conflictCurrent = current
                do {
                    // C-Gate R2 P2 #5: Preserve any typing performed while `writeNote` was awaiting before marking conflict.
                    if body != draftBody || status != draftStatus {
                        _ = try outbox.removeNoteOutbox(environmentID: environmentID, path: path)
                        _ = try outbox.enqueue(
                            environmentID: environmentID,
                            path: path,
                            title: title,
                            body: body,
                            status: status,
                            tags: draftTags,
                            baseRevision: draftRevision
                        )
                    }
                    _ = try outbox.markConflict(
                        environmentID: environmentID,
                        path: path,
                        remote: current
                    )
                } catch {
                    errorMessage = error.localizedDescription
                    return false
                }
                errorMessage = NotesL10n.noteChangedOnHubError()
                return false
            }
        } catch {
            let msg = error.localizedDescription
            let isRevoked = (try? client.isNotesEnvironmentRevoked(environmentID: environmentID)) == true
                || (try? outbox.isRevokedEnv(environmentID: environmentID)) == true
            if !isRevoked {
                // Preserve any newer concurrent edit & tags written during the in-flight await.
                let live = outbox.entry(environmentID: environmentID, path: path)
                let hasNewerConcurrentEdit = live.map { $0.localUpdatedAtMs > inFlightEntry.localUpdatedAtMs } ?? false
                let userEditedInMemory = (body != draftBody || status != draftStatus)
                let keepTitle = hasNewerConcurrentEdit ? live?.title : draftTitle
                let keepBody = userEditedInMemory ? body : (hasNewerConcurrentEdit ? (live?.body ?? draftBody) : draftBody)
                let keepStatus = userEditedInMemory ? status : (hasNewerConcurrentEdit ? (live?.status ?? draftStatus) : draftStatus)
                let keepTags = live?.tags ?? draftTags
                let keepRevision = hasNewerConcurrentEdit ? live?.baseRevision : draftRevision
                do {
                    _ = try outbox.removeNoteOutbox(environmentID: environmentID, path: path)
                    _ = try outbox.enqueue(
                        environmentID: environmentID,
                        path: path,
                        title: keepTitle,
                        body: keepBody,
                        status: keepStatus,
                        tags: keepTags,
                        baseRevision: keepRevision
                    )
                } catch let persistError {
                    errorMessage = "\(msg) (\(persistError.localizedDescription))"
                    return false
                }
            }
            errorMessage = msg
            return false
        }
    }

    /// Cancel in the editor's toolbar.
    public func cancelEditing() {
        discardEdits()
    }

    public func discardEdits() {
        mutationGeneration &+= 1
        body = savedBody
        status = savedStatus
        isEditing = false
        if let entry = outbox.entry(environmentID: environmentID, path: path), !entry.isConflict {
            _ = try? outbox.removeNoteOutbox(environmentID: environmentID, path: path)
        }
    }

    @discardableResult
    public func delete() async -> Bool {
        guard canEdit, !isDeleting, !isSaving else { return false }
        mutationGeneration &+= 1
        isDeleting = true
        errorMessage = nil
        defer { isDeleting = false }
        do {
            try await client.deleteNote(environmentID: environmentID, path: path, baseRevision: revision)
            _ = try? outbox.removeNoteOutbox(environmentID: environmentID, path: path)
            return true
        } catch {
            errorMessage = error.localizedDescription
            return false
        }
    }
}

// MARK: - Note Start Work View Model

@Observable
@MainActor
public final class NoteStartWorkViewModel {
    public let environmentID: String
    public let path: String
    private let client: any GoatCoreClientProtocol

    public var hosts: [GoatNoteWorkHost] = []
    public var projectsByHost: [String: [GoatNoteWorkProject]] = [:]
    public var modelsByHost: [String: [GoatNoteWorkModelOption]] = [:]
    public var selectedHostID: String?
    public var selectedProjectID: String?
    public var selectedModelID: String?
    public var isLoading: Bool = false
    public var isLaunching: Bool = false
    public var errorMessage: String?

    /// Captured idempotency key for this launch attempt so retries never create duplicate threads.
    private var capturedClientRequestID: String?

    public init(
        environmentID: String,
        path: String,
        client: any GoatCoreClientProtocol
    ) {
        self.environmentID = environmentID
        self.path = path
        self.client = client
    }

    public var projectsForSelectedHost: [GoatNoteWorkProject] {
        guard let hostID = selectedHostID else { return [] }
        return projectsByHost[hostID] ?? []
    }

    public var modelsForSelectedHost: [GoatNoteWorkModelOption] {
        guard let hostID = selectedHostID else { return [] }
        return modelsByHost[hostID] ?? []
    }

    public var canLaunch: Bool {
        !isLoading && !isLaunching && selectedHostID != nil && selectedProjectID != nil
    }

    public func load() async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            let snapshot = try await client.loadNoteWorkTargets(environmentID: environmentID)
            hosts = snapshot.hosts
            projectsByHost = snapshot.projectsByHost
            modelsByHost = snapshot.modelsByHost
            if selectedHostID == nil || !hosts.contains(where: { $0.id == selectedHostID }) {
                selectedHostID = hosts.first?.id
            }
            syncProjectSelection()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func selectHost(_ hostID: String) {
        guard hostID != selectedHostID, !isLaunching else { return }
        selectedHostID = hostID
        selectedModelID = nil
        capturedClientRequestID = nil
        syncProjectSelection()
    }

    public func selectProject(_ projectID: String) {
        guard projectID != selectedProjectID, !isLaunching else { return }
        selectedProjectID = projectID
        capturedClientRequestID = nil
    }

    public func launch() async -> GoatThreadRef? {
        guard let hostID = selectedHostID, let projectID = selectedProjectID, !isLaunching else { return nil }
        isLaunching = true
        errorMessage = nil
        defer { isLaunching = false }
        let requestID = capturedClientRequestID ?? UUID().uuidString
        capturedClientRequestID = requestID
        do {
            let ref = try await client.startWorkFromNote(
                environmentID: environmentID,
                path: path,
                targetEnvironmentID: hostID,
                projectID: projectID,
                modelID: selectedModelID,
                clientRequestID: requestID
            )
            capturedClientRequestID = nil
            return ref
        } catch {
            errorMessage = error.localizedDescription
            return nil
        }
    }

    private func syncProjectSelection() {
        let projects = projectsForSelectedHost
        if selectedProjectID == nil || !projects.contains(where: { $0.id == selectedProjectID }) {
            selectedProjectID = projects.first?.id
        }
    }
}
