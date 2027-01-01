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
public final class NoteDetailViewModel: NoteDeliveryObserving {
    public let environmentID: String
    public let path: String
    public private(set) var canEdit: Bool
    let client: any GoatCoreClientProtocol
    private let outbox: GoatNotesOutboxStore
    private let coordinator: NotesDeliveryCoordinator
    private let worker: NotesOutboxWorker

    public var title: String
    public var body: String = "" { didSet { typingDidChange() } }
    public var status: GoatNoteStatus = .idea { didSet { typingDidChange() } }
    public var revision: String? { didSet { typingDidChange() } }
    public var isEditing: Bool = false { didSet { typingDidChange() } }
    public var isLoading: Bool = false
    public var isSaving: Bool = false
    public var isDeleting: Bool = false
    public private(set) var isSyncing: Bool = false
    public var errorMessage: String?
    public var conflictCurrent: GoatNoteDocument?
    public var hasLoaded: Bool = false
    /// The edit saved on this phone that the hub does not have yet.
    public private(set) var savedDraft: GoatNoteOutboxEntry?
    /// Threads started from this note.
    public private(set) var threads: [GoatNoteThreadLink] = []
    /// False until the note's text is known, so a tap on a status cannot save an empty body over it.
    public private(set) var isBodyAvailable: Bool

    /// What Cancel returns to: the saved draft, or the hub's version when there is none.
    private var savedBody: String = "" { didSet { typingDidChange() } }
    private var savedStatus: GoatNoteStatus = .idea { didSet { typingDidChange() } }
    /// Where typing that was not saved is kept. Nil keeps it only in the open editor.
    @ObservationIgnored let typing: NoteTypingStore?
    /// The kept typing is this editor's own.
    @ObservationIgnored var holdsTyping = false
    /// False until the note is set up.
    @ObservationIgnored private(set) var followsTyping = false
    private var loadGeneration: UInt64 = 0
    private var mutationGeneration: UInt64 = 0

    public convenience init(
        environmentID: String,
        path: String,
        client: any GoatCoreClientProtocol,
        outbox: GoatNotesOutboxStore? = nil,
        coordinator: NotesDeliveryCoordinator? = nil,
        startEditing: Bool = false
    ) {
        self.init(
            environmentID: environmentID, path: path, client: client, outbox: outbox, coordinator: coordinator,
            startEditing: startEditing, typing: nil
        )
    }

    init(
        environmentID: String,
        path: String,
        client: any GoatCoreClientProtocol,
        outbox: GoatNotesOutboxStore? = nil,
        coordinator: NotesDeliveryCoordinator? = nil,
        startEditing: Bool = false,
        typing: NoteTypingStore?
    ) {
        self.environmentID = environmentID
        self.path = path
        self.client = client
        self.typing = typing
        let resolvedOutbox = outbox ?? GoatNotesOutboxStore.forClient(client)
        let resolvedCoordinator = coordinator ?? .shared
        self.outbox = resolvedOutbox
        self.coordinator = resolvedCoordinator
        self.worker = NotesOutboxWorker(client: client, outbox: resolvedOutbox, coordinator: resolvedCoordinator)
        self.canEdit = client.canEditNotes(environmentID: environmentID)
        let last = path.split(separator: "/").last.map(String.init) ?? path
        self.title = last.hasSuffix(".md") ? String(last.dropLast(3)) : last
        self.isBodyAvailable = startEditing
        self.isEditing = startEditing && self.canEdit
        if let draft = resolvedOutbox.entry(environmentID: environmentID, path: path) {
            show(draft)
            self.hasLoaded = true
        }
        bringTypingBack()
        followsTyping = true
        resolvedCoordinator.addObserver(self)
    }

    /// Opens the editor with what was typed here before and not saved. It keeps the version it started from, so a hub that
    /// changed meanwhile is a conflict and is not written over.
    private func bringTypingBack() {
        guard let typed = typing?.record(for: deliveryKey), let typedStatus = GoatNoteStatus(rawValue: typed.status) else { return }
        if savedDraft == nil {
            title = typed.title
            savedBody = typed.savedBody
            savedStatus = GoatNoteStatus(rawValue: typed.savedStatus) ?? .idea
            revision = typed.revision
        }
        guard typed.body != savedBody || typedStatus != savedStatus else {
            // Saved after all, right before the app ended.
            typing?.remove(deliveryKey)
            return
        }
        body = typed.body
        status = typedStatus
        isEditing = true
        isBodyAvailable = true
        hasLoaded = true
        holdsTyping = true
    }

    var typingRecord: NoteTypingRecord {
        NoteTypingRecord(
            environmentID: environmentID, path: path, title: title, body: body, status: status.rawValue,
            savedBody: savedBody, savedStatus: savedStatus.rawValue, revision: revision
        )
    }

    var deliveryKey: NoteDeliveryKey {
        NoteDeliveryKey(environmentID: environmentID, path: path)
    }

    private var storedDraft: GoatNoteOutboxEntry? {
        outbox.entry(environmentID: environmentID, path: path)
    }

    public var isDirty: Bool {
        body != savedBody || status != savedStatus
    }

    public var hasConflict: Bool {
        conflictCurrent != nil
    }

    /// The editor holds typing that was not saved. A running save has stored what it sends, so only typing added since then
    /// counts.
    public var shouldPreventLeave: Bool {
        isEditing && isDirty
    }

    public var canRefresh: Bool {
        !isDirty && !isEditing && !isSaving && !isDeleting && !isSyncing && !isLoading
    }

    // MARK: Load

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
        let draft = storedDraft
        if let draft, !draft.isUntouchedNewNote {
            updateAccess()
            if keepsTyping { savedDraft = draft } else { show(draft) }
            hasLoaded = true
            return
        }
        do {
            let doc = try await client.readNote(environmentID: environmentID, path: path)
            guard isCurrent(generation, mutationGen) else { return }
            updateAccess()
            hasLoaded = true
            // Typing keeps the revision it was based on, so saving it over a newer hub version becomes a conflict.
            if keepsTyping {
                // The hub holds the very text the typing started from, under a newer revision: this phone's own edit was delivered.
                if storedDraft == nil, doc.body == savedBody, doc.status == savedStatus { revision = doc.revision }
                return
            }
            if storedDraft?.isUntouchedNewNote == true {
                // The list added an empty row for a note the hub already has. It holds no text.
                _ = try? outbox.removeNoteOutbox(environmentID: environmentID, path: path)
            }
            show(doc)
        } catch {
            guard isCurrent(generation, mutationGen) else { return }
            updateAccess()
            hasLoaded = true
            if let draft {
                // A brand-new note: let the person write it.
                if !keepsTyping { show(draft) }
            } else if !isEditing {
                errorMessage = error.localizedDescription
            }
        }
    }

    private func isCurrent(_ generation: UInt64, _ mutationGen: UInt64) -> Bool {
        generation == loadGeneration && mutationGen == mutationGeneration && !isSaving && !isDeleting
    }

    private var keepsTyping: Bool { isEditing && isDirty }

    private func updateAccess() {
        canEdit = client.canEditNotes(environmentID: environmentID)
        if !canEdit, !keepsTyping { isEditing = false }
    }

    private func show(_ draft: GoatNoteOutboxEntry) {
        if let draftTitle = draft.title, !draftTitle.isEmpty { title = draftTitle }
        body = draft.body
        status = draft.status
        continueFrom(draft)
        errorMessage = draft.lastError.map(NotesL10n.savedDraftError)
        if threads.isEmpty { threads = draft.conflictCurrent?.threads ?? [] }
    }

    private func show(_ doc: GoatNoteDocument) {
        title = doc.title
        body = doc.body
        status = doc.status
        savedBody = doc.body
        savedStatus = doc.status
        revision = doc.revision
        conflictCurrent = nil
        savedDraft = nil
        threads = doc.threads
        isBodyAvailable = true
    }

    /// The stored draft is now what Cancel returns to and what the next save builds on. The editor's text is left alone.
    private func continueFrom(_ draft: GoatNoteOutboxEntry) {
        savedDraft = draft
        savedBody = draft.body
        savedStatus = draft.status
        revision = draft.baseRevision
        conflictCurrent = draft.conflictCurrent
        isBodyAvailable = true
    }

    /// Sends this note's draft now, then reads the hub again (RN "Refresh / sync").
    public func refreshAndSync() async {
        guard canRefresh else { return }
        isSyncing = true
        defer { isSyncing = false }
        await worker.flush(environmentID: environmentID, requestedPath: path)
        let failure = storedDraft == nil ? nil : worker.failureMessage(environmentID: environmentID, path: path)
        await load()
        if let failure, errorMessage == nil { errorMessage = failure }
    }

    // MARK: Save

    @discardableResult
    public func save() async -> Bool {
        guard canEdit || isEditing, !isSaving, !isDeleting else { return false }
        mutationGeneration &+= 1
        isSaving = true
        errorMessage = nil
        defer {
            isSaving = false
            savedDraft = storedDraft
        }
        let key = deliveryKey
        if coordinator.isDelivering(key) {
            // The worker is sending an older edit. Store this one before waiting for it.
            guard storeEdit() else { return false }
        }
        await coordinator.acquire(key)
        defer { coordinator.release(key) }
        adoptAcknowledgedDelivery()

        guard canEdit else {
            // The hub stopped accepting edits while the editor was open. Keep the text on this phone.
            guard storeEdit() else { return false }
            isEditing = false
            return true
        }
        let draftBody = body
        let draftStatus = status
        let sent: GoatNoteOutboxEntry
        do {
            let clientRevoked = (try? client.isNotesEnvironmentRevoked(environmentID: environmentID)) == true
            let outboxRevoked = try outbox.isRevokedEnv(environmentID: environmentID)
            if clientRevoked || outboxRevoked {
                errorMessage = NotesL10n.revokedEditError()
                return false
            }
            if storedDraft?.inFlight == true {
                // This save holds the note, so nobody is sending it: the request that set the mark is gone.
                try outbox.releaseInFlight(environmentID: environmentID, path: path)
            }
            if let existing = storedDraft, existing.isConflict || existing.inFlight {
                // A conflict needs a choice first. The new text joins the stored draft and is not sent.
                if isDirty, !storeEdit() { return false }
                conflictCurrent = existing.conflictCurrent
                errorMessage = existing.isConflict ? NotesL10n.unresolvedConflictSaveError() : NotesL10n.noteStillSyncing()
                return false
            }
            guard storeEdit() else { return false }
            coordinator.forgetAcknowledged(key)
            sent = try outbox.markInFlight(environmentID: environmentID, path: path)
        } catch {
            errorMessage = error.localizedDescription
            return false
        }

        do {
            let outcome = try await client.writeNote(
                environmentID: environmentID,
                path: path,
                body: sent.body,
                status: sent.status,
                baseRevision: sent.baseRevision
            )
            switch outcome {
            case .saved(let doc):
                let remaining = try outbox.settleDelivery(of: sent, savedRevision: doc.revision)
                title = doc.title
                revision = doc.revision
                conflictCurrent = nil
                if !doc.threads.isEmpty { threads = doc.threads }
                // S1-P0-6: Fence against in-flight typing while `writeNote` was awaiting!
                let userEditedDuringSave = (body != draftBody || status != draftStatus)
                savedBody = doc.body
                savedStatus = doc.status
                if let remaining { continueFrom(remaining) }
                if userEditedDuringSave {
                    // Keep the user's live edits & keep the editor open so newer keystrokes are never wiped.
                    isEditing = true
                } else {
                    body = savedBody
                    status = savedStatus
                    isEditing = remaining == nil ? false : isEditing
                }
                return true
            case .conflict(let current):
                try outbox.recordConflict(environmentID: environmentID, path: path, remote: current)
                conflictCurrent = current
                // C-Gate R2 P2 #5: typing done while `writeNote` was awaiting joins the conflicted draft.
                if body != draftBody || status != draftStatus {
                    guard storeEdit() else { return false }
                }
                errorMessage = NotesL10n.noteChangedOnHubError()
                return false
            }
        } catch {
            keepDraftAfterFailure(sent: sent, message: error.localizedDescription)
            return false
        }
    }

    /// Writes the editor's text into the outbox. The text it replaces there is never removed first.
    private func storeEdit() -> Bool {
        do {
            let stored = try outbox.enqueue(
                environmentID: environmentID,
                path: path,
                title: title,
                body: body,
                status: status,
                tags: storedDraft?.tags ?? [],
                baseRevision: revision
            )
            continueFrom(stored)
            return true
        } catch {
            errorMessage = error.localizedDescription
            return false
        }
    }

    private func keepDraftAfterFailure(sent: GoatNoteOutboxEntry, message: String) {
        errorMessage = message
        let isRevoked = (try? client.isNotesEnvironmentRevoked(environmentID: environmentID)) == true
            || (try? outbox.isRevokedEnv(environmentID: environmentID)) == true
        do {
            let live = try outbox.releaseInFlight(environmentID: environmentID, path: path, sentUpdatedAtMs: sent.localUpdatedAtMs)
            guard !isRevoked else { return }
            if let live, body == sent.body, status == sent.status {
                // Nothing was typed meanwhile. The stored row can only be the same or newer.
                continueFrom(live)
                body = live.body
                status = live.status
            } else if !storeEdit() {
                errorMessage = "\(message) (\(errorMessage ?? ""))"
            }
        } catch let persistError {
            errorMessage = "\(message) (\(persistError.localizedDescription))"
        }
    }

    // MARK: Background delivery

    /// The worker sent the exact text this editor started from: continue on the revision the hub gave it, so the next
    /// save does not conflict with this phone's own edit (RN `outbox-controller.ts` `continues`).
    @discardableResult
    private func adoptAcknowledgedDelivery() -> Bool {
        guard storedDraft == nil, let delivery = coordinator.acknowledgedDelivery(deliveryKey),
              delivery.base == revision, delivery.body == savedBody, delivery.status == savedStatus else { return false }
        let hadTyping = isDirty
        mutationGeneration &+= 1
        revision = delivery.saved.revision
        savedBody = delivery.saved.body
        savedStatus = delivery.saved.status
        savedDraft = nil
        conflictCurrent = nil
        title = delivery.saved.title
        if !delivery.saved.threads.isEmpty { threads = delivery.saved.threads }
        if !hadTyping {
            body = savedBody
            status = savedStatus
        }
        return true
    }

    public func noteDeliveryDidSettle(_ key: NoteDeliveryKey, outcome: NoteDeliveryOutcome) {
        // A waiting save looks at the result itself once it holds the note.
        guard key == deliveryKey, !isSaving, !isDeleting else { return }
        savedDraft = storedDraft
        switch outcome {
        case .saved:
            if adoptAcknowledgedDelivery() {
                errorMessage = nil
            } else if !isEditing, !isDirty {
                Task { await load() }
            }
        case .conflict(let current):
            mutationGeneration &+= 1
            conflictCurrent = current
            errorMessage = NotesL10n.noteChangedOnHubError()
        case .failed(let message):
            if !isEditing { errorMessage = message }
        }
    }

    // MARK: Cancel, discard, delete

    /// Cancel in the editor: drops typing that was not saved and leaves the editor. The draft saved on this phone stays,
    /// and is what the note shows afterwards.
    public func cancelEditing() {
        guard !isSaving else { return }
        mutationGeneration &+= 1
        if let draft = storedDraft { continueFrom(draft) }
        body = savedBody
        status = savedStatus
        isEditing = false
    }

    /// Removes the draft saved on this phone. Only the confirmed "Discard saved edits" action calls this.
    /// `expectedUpdatedAtMs` is the draft the person was asked about; a newer one is kept.
    @discardableResult
    public func discardEdits(expectedUpdatedAtMs: UInt64? = nil) -> Bool {
        guard !isSaving, !isDeleting else { return false }
        if let draft = storedDraft {
            guard !draft.inFlight, !coordinator.isDelivering(deliveryKey),
                  expectedUpdatedAtMs == nil || expectedUpdatedAtMs == draft.localUpdatedAtMs else {
                if draft.inFlight, !coordinator.isDelivering(deliveryKey) {
                    // Left by a request that is gone. Cleared here, so discarding works when the person asks again.
                    _ = try? outbox.releaseInFlight(environmentID: environmentID, path: path)
                }
                savedDraft = storedDraft ?? draft
                errorMessage = NotesL10n.draftChangedBeforeDiscard()
                return false
            }
            do {
                _ = try outbox.removeNoteOutbox(environmentID: environmentID, path: path)
            } catch {
                errorMessage = error.localizedDescription
                return false
            }
        }
        mutationGeneration &+= 1
        coordinator.forgetAcknowledged(deliveryKey)
        body = ""
        status = .idea
        savedBody = ""
        savedStatus = .idea
        revision = nil
        savedDraft = nil
        conflictCurrent = nil
        errorMessage = nil
        isEditing = false
        isBodyAvailable = false
        hasLoaded = false
        return true
    }

    @discardableResult
    public func delete() async -> Bool {
        guard canEdit, !isDeleting, !isSaving else { return false }
        mutationGeneration &+= 1
        isDeleting = true
        errorMessage = nil
        defer { isDeleting = false }
        await coordinator.acquire(deliveryKey)
        defer { coordinator.release(deliveryKey) }
        adoptAcknowledgedDelivery()
        if let draft = storedDraft {
            // RN refuses too: deleting the hub's note must not take an unsynced edit with it.
            savedDraft = draft
            errorMessage = NotesL10n.deleteBlockedByDraft()
            return false
        }
        do {
            try await client.deleteNote(environmentID: environmentID, path: path, baseRevision: revision)
            coordinator.forgetAcknowledged(deliveryKey)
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
    let client: any GoatCoreClientProtocol

    public var hosts: [GoatNoteWorkHost] = []
    public var projectsByHost: [String: [GoatNoteWorkProject]] = [:]
    public var modelsByHost: [String: [GoatNoteWorkModelOption]] = [:]
    public var selectedHostID: String?
    public var selectedProjectID: String?
    public var selectedModelID: String?
    public var isLoading: Bool = false
    public var isLaunching: Bool = false
    public var errorMessage: String?
    @ObservationIgnored var isOnScreen = true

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
        let modelID = selectedModelID
        isLaunching = true
        errorMessage = nil
        defer { isLaunching = false }
        // The note becomes the first message of an agent.
        guard await agreesToAIData(hostID: hostID, projectID: projectID, modelID: modelID) else { return nil }
        let requestID = capturedClientRequestID ?? UUID().uuidString
        capturedClientRequestID = requestID
        do {
            let ref = try await client.startWorkFromNote(
                environmentID: environmentID,
                path: path,
                targetEnvironmentID: hostID,
                projectID: projectID,
                modelID: modelID,
                clientRequestID: requestID
            )
            capturedClientRequestID = nil
            return isOnScreen ? ref : nil // A late answer opens nothing over the page the person has gone to.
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
