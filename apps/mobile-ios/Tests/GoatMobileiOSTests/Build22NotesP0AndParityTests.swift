import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Build22NotesP0AndParityTests: XCTestCase {
    private nonisolated static let env = "studio"
    private nonisolated static let path = "standup.md"

    // MARK: - Fakes

    /// A hub with revisions: a write on an old revision conflicts, as the real one does.
    @dynamicMemberLookup
    private final class FakeHub: GoatCoreClientForwarding, @unchecked Sendable {
        struct Write: Equatable {
            let path: String
            let body: String
            let base: String?
        }

        struct State {
            var notes: [String: GoatNoteDocument] = [:]
            var writes: [Write] = []
            var probeCount = 0
            var nextRevision = 1
            var writeError: (any Error)?
            var access: NotesHubAccessState = .editable
            var accessAfterProbe: NotesHubAccessState?
            /// Holds the next write, or read, until the test opens it.
            var writeGate: Gate?
            var nextReadGate: Gate?
        }

        let base = PreviewGoatCoreClient()
        private let lock = NSLock()
        private var state = State()

        subscript<Value>(dynamicMember member: WritableKeyPath<State, Value>) -> Value {
            get { lock.withLock { state[keyPath: member] } }
            set { lock.withLock { state[keyPath: member] = newValue } }
        }

        func setAccess(_ access: NotesHubAccessState, afterProbe: NotesHubAccessState? = nil) {
            lock.withLock { state.access = access; state.accessAfterProbe = afterProbe }
        }

        @discardableResult
        func seed(_ path: String, body: String, threads: [GoatNoteThreadLink] = []) -> GoatNoteDocument {
            lock.withLock { store(path, body: body, status: .idea, threads: threads) }
        }

        func note(_ path: String) -> GoatNoteDocument? { lock.withLock { state.notes[path] } }

        private func store(_ path: String, body: String, status: GoatNoteStatus, threads: [GoatNoteThreadLink]) -> GoatNoteDocument {
            let saved = GoatNoteDocument(
                environmentID: Build22NotesP0AndParityTests.env, path: path, title: path, body: body,
                status: status, revision: "hub-\(state.nextRevision)", threads: threads
            )
            state.nextRevision += 1
            state.notes[path] = saved
            return saved
        }

        func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }
        var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }

        func canEditNotes(environmentID: String) -> Bool { notesAccessState(environmentID: environmentID) == .editable }
        func notesAccessState(environmentID: String) -> NotesHubAccessState { lock.withLock { state.access } }

        func loadNotesFeed(environmentID: String) async throws -> GoatNoteFeedSnapshot {
            lock.withLock {
                state.probeCount += 1
                if let next = state.accessAfterProbe { state.access = next }
            }
            return GoatNoteFeedSnapshot(notes: [], canEdit: true)
        }

        func readNote(environmentID: String, path: String) async throws -> GoatNoteDocument {
            let found = note(path)
            let held = lock.withLock { () -> Gate? in
                defer { state.nextReadGate = nil }
                return state.nextReadGate
            }
            await held?.enterAndWait()
            guard let found else { throw GoatCoreError.rpcFailure(message: "not found") }
            return found
        }

        func writeNote(
            environmentID: String, path: String, body: String, status: GoatNoteStatus, baseRevision: String?
        ) async throws -> GoatNoteWriteOutcome {
            let held = lock.withLock { () -> Gate? in
                state.writes.append(Write(path: path, body: body, base: baseRevision))
                defer { state.writeGate = nil }
                return state.writeGate
            }
            await held?.enterAndWait()
            return try lock.withLock {
                if let error = state.writeError { throw error }
                if let current = state.notes[path], current.revision != baseRevision { return .conflict(current: current) }
                return .saved(store(path, body: body, status: status, threads: state.notes[path]?.threads ?? []))
            }
        }
    }

    @MainActor
    private final class Gate {
        private var entered = false
        private var opened = false
        private var enteredWaiter: CheckedContinuation<Void, Never>?
        private var openWaiter: CheckedContinuation<Void, Never>?

        func enterAndWait() async {
            entered = true
            enteredWaiter?.resume()
            enteredWaiter = nil
            if !opened { await withCheckedContinuation { openWaiter = $0 } }
        }

        func waitUntilEntered() async {
            if !entered { await withCheckedContinuation { enteredWaiter = $0 } }
        }

        func open() {
            opened = true
            openWaiter?.resume()
            openWaiter = nil
        }
    }

    /// The outbox with the Rust store's size limit on the hub version kept next to a conflict.
    private final class SmallConflictBackend: GoatNotesOutboxBackend, @unchecked Sendable {
        let inner = GoatNotesOutboxStore(backend: nil).underlyingBackend
        func enqueueNoteOutbox(
            environmentID: String, path: String, title: String?, body: String, status: GoatNoteStatus?,
            tags: [String], baseRevision: String?, nowMs: UInt64
        ) throws -> GoatNoteOutboxEntry {
            try inner.enqueueNoteOutbox(environmentID: environmentID, path: path, title: title, body: body, status: status, tags: tags, baseRevision: baseRevision, nowMs: nowMs)
        }
        func listNoteOutbox(environmentID: String?) throws -> [GoatNoteOutboxEntry] { try inner.listNoteOutbox(environmentID: environmentID) }
        func markNoteOutboxInFlight(environmentID: String, path: String) throws -> GoatNoteOutboxEntry { try inner.markNoteOutboxInFlight(environmentID: environmentID, path: path) }
        func ackNoteOutbox(environmentID: String, path: String, sentUpdatedAtMs: UInt64, newRevision: String) throws -> GoatNoteOutboxEntry? { try inner.ackNoteOutbox(environmentID: environmentID, path: path, sentUpdatedAtMs: sentUpdatedAtMs, newRevision: newRevision) }
        func markNoteOutboxConflict(environmentID: String, path: String, remoteNoteJSON: String) throws -> GoatNoteOutboxEntry {
            guard remoteNoteJSON.utf8.count < 400 else { throw GoatCoreError.rpcFailure(message: "conflict remote json too large") }
            return try inner.markNoteOutboxConflict(environmentID: environmentID, path: path, remoteNoteJSON: remoteNoteJSON)
        }
        func resolveNoteOutboxConflict(environmentID: String, path: String, keepMine: Bool, newBaseRevision: String?) throws -> GoatNoteOutboxEntry? { try inner.resolveNoteOutboxConflict(environmentID: environmentID, path: path, keepMine: keepMine, newBaseRevision: newBaseRevision) }
        func removeNoteOutbox(environmentID: String, path: String) throws -> Bool { try inner.removeNoteOutbox(environmentID: environmentID, path: path) }
        func revokeEnvironment(environmentID: String, reason: GoatRevokedEnvReason, nowMs: UInt64) throws -> GoatRevokedEnvTombstone {
            try inner.revokeEnvironment(environmentID: environmentID, reason: reason, nowMs: nowMs)
        }
        func reinstateEnvironment(environmentID: String) throws -> GoatRevokedEnvTombstone? { try inner.reinstateEnvironment(environmentID: environmentID) }
        func getRevokedEnvTombstone(environmentID: String) throws -> GoatRevokedEnvTombstone? { try inner.getRevokedEnvTombstone(environmentID: environmentID) }
        func isEnvironmentRevoked(environmentID: String) throws -> Bool { try inner.isEnvironmentRevoked(environmentID: environmentID) }
        func listRevokedEnvs() throws -> [GoatRevokedEnvTombstone] { try inner.listRevokedEnvs() }
    }

    /// One hub, one outbox and one coordinator, as in the app, but private to a test.
    @MainActor
    private final class Bench {
        let hub = FakeHub()
        let outbox: GoatNotesOutboxStore
        let coordinator = NotesDeliveryCoordinator()
        var connected: Set<String> = [Build22NotesP0AndParityTests.env]
        lazy var worker = NotesOutboxWorker(client: hub, outbox: outbox, coordinator: coordinator) { [unowned self] in connected }

        init(backend: (any GoatNotesOutboxBackend)? = nil) { outbox = GoatNotesOutboxStore(backend: backend) }
        func detail(_ path: String = Build22NotesP0AndParityTests.path, editing: Bool = false) -> NoteDetailViewModel {
            NoteDetailViewModel(
                environmentID: Build22NotesP0AndParityTests.env, path: path, client: hub,
                outbox: outbox, coordinator: coordinator, startEditing: editing
            )
        }

        @discardableResult
        func draft(_ body: String, path: String = Build22NotesP0AndParityTests.path, base: String? = nil) throws -> GoatNoteOutboxEntry {
            try outbox.enqueue(environmentID: Build22NotesP0AndParityTests.env, path: path, body: body, status: .doing, tags: ["ios"], baseRevision: base)
        }

        func row(_ path: String = Build22NotesP0AndParityTests.path) -> GoatNoteOutboxEntry? {
            outbox.entry(environmentID: Build22NotesP0AndParityTests.env, path: path)
        }
    }

    private static let offline = GoatCoreError.rpcFailure(message: "offline")

    // MARK: - P0-01: Cancel never deletes an unsynced draft

    func testCancelAfterReopeningAnUnsyncedDraftKeepsTheOnlyCopy() async throws {
        let client = PreviewGoatCoreClient()
        client.forcedError = GoatCoreError.rpcFailure(message: "offline")
        let outbox = GoatNotesOutboxStore(backend: nil)

        // A save fails while offline, so the outbox holds the only copy.
        let first = NoteDetailViewModel(environmentID: Self.env, path: Self.path, client: client, outbox: outbox, startEditing: true)
        first.body = "Written on the train"
        first.status = .doing
        let saved = await first.save()
        XCTAssertFalse(saved)
        XCTAssertEqual(outbox.entry(environmentID: Self.env, path: Self.path)?.body, "Written on the train")

        // The person reopens the note, taps Edit and then Cancel without typing.
        let reopened = NoteDetailViewModel(environmentID: Self.env, path: Self.path, client: client, outbox: outbox)
        await reopened.load()
        reopened.isEditing = true
        XCTAssertFalse(reopened.isDirty)
        reopened.cancelEditing()

        XCTAssertFalse(reopened.isEditing)
        XCTAssertEqual(reopened.body, "Written on the train")
        let draft = try XCTUnwrap(outbox.entry(environmentID: Self.env, path: Self.path), "Cancel deleted the only unsynced copy")
        XCTAssertEqual(draft.body, "Written on the train")
        XCTAssertEqual(draft.status, .doing)
    }

    func testCancelWithNewTypingDropsOnlyTheTypingAndKeepsTheSavedDraft() async throws {
        let outbox = GoatNotesOutboxStore(backend: nil)
        _ = try outbox.enqueue(environmentID: Self.env, path: Self.path, body: "Saved draft", status: .doing, baseRevision: "rev-1")
        let viewModel = NoteDetailViewModel(environmentID: Self.env, path: Self.path, client: PreviewGoatCoreClient(), outbox: outbox, startEditing: true)
        viewModel.body = "Saved draft plus typing"
        XCTAssertTrue(viewModel.isDirty)

        viewModel.cancelEditing()

        XCTAssertEqual(viewModel.body, "Saved draft")
        XCTAssertFalse(viewModel.isEditing)
        XCTAssertEqual(outbox.entry(environmentID: Self.env, path: Self.path)?.body, "Saved draft")
    }

    func testCancelAfterAFailedSaveShowsTheStoredDraftSoAStatusTapCannotOverwriteIt() async throws {
        let bench = Bench()
        bench.hub.seed(Self.path, body: "Hub text")
        let note = bench.detail()
        await note.load()
        note.isEditing = true
        note.body = "Phone text"
        bench.hub.writeError = Self.offline
        let saved = await note.save()
        XCTAssertFalse(saved)
        XCTAssertFalse(note.isDirty, "The text is stored, so there is nothing left to confirm")

        note.cancelEditing()
        XCTAssertEqual(note.body, "Phone text")

        // A status tap outside the editor saves at once.
        bench.hub.writeError = nil
        note.status = .done
        let tapped = await note.save()
        XCTAssertTrue(tapped)
        XCTAssertEqual(bench.hub.note(Self.path)?.body, "Phone text")
        XCTAssertNil(bench.row())
    }

    func testCancelOnAConflictedDraftKeepsTheDraftAndTheConflict() async throws {
        let bench = Bench()
        let hubNote = bench.hub.seed(Self.path, body: "Hub text")
        try bench.draft("Phone text", base: "older")
        _ = try bench.outbox.markConflict(environmentID: Self.env, path: Self.path, remote: hubNote)
        let note = bench.detail(editing: true)

        note.body = "Phone text and more"
        let saved = await note.save()
        XCTAssertFalse(saved)
        XCTAssertTrue(bench.hub.writes.isEmpty)
        XCTAssertEqual(bench.row()?.body, "Phone text and more", "Typing joins the stored draft")

        note.cancelEditing()
        XCTAssertEqual(note.body, "Phone text and more")
        XCTAssertEqual(bench.row()?.isConflict, true)
        XCTAssertTrue(note.hasConflict)
    }

    func testUnsavedTypingBlocksLeavingUntilItIsSavedOrCancelled() async throws {
        let bench = Bench()
        bench.hub.seed(Self.path, body: "Hub text")
        let note = bench.detail()
        await note.load()
        note.isEditing = true
        XCTAssertFalse(note.shouldPreventLeave)
        note.body = "Typing"
        XCTAssertTrue(note.shouldPreventLeave)
        note.cancelEditing()
        XCTAssertFalse(note.shouldPreventLeave)

        // During a save only typing the save does not carry blocks leaving.
        let gate = Gate()
        bench.hub.writeGate = gate
        note.isEditing = true
        note.body = "Sent"
        let save = Task { await note.save() }
        await gate.waitUntilEntered()
        XCTAssertFalse(note.shouldPreventLeave, "The text being sent is stored")
        note.body = "Sent plus typing"
        XCTAssertTrue(note.shouldPreventLeave)
        gate.open()
        _ = await save.value
        XCTAssertTrue(note.shouldPreventLeave)
        XCTAssertEqual(note.body, "Sent plus typing")
    }

    func testDiscardRemovesOnlyTheDraftThePersonWasAskedAbout() async throws {
        let bench = Bench()
        bench.hub.seed(Self.path, body: "Hub text")
        let asked = try bench.draft("First")
        try bench.draft("Second")
        let note = bench.detail()

        XCTAssertFalse(note.discardEdits(expectedUpdatedAtMs: asked.localUpdatedAtMs))
        XCTAssertEqual(bench.row()?.body, "Second")
        XCTAssertNotNil(note.errorMessage)
        _ = try bench.outbox.markInFlight(environmentID: Self.env, path: Self.path)
        XCTAssertFalse(note.discardEdits(), "A draft that is being sent stays")
        _ = try bench.outbox.releaseInFlight(environmentID: Self.env, path: Self.path)

        let shown = try XCTUnwrap(bench.row())
        XCTAssertTrue(note.discardEdits(expectedUpdatedAtMs: shown.localUpdatedAtMs))
        XCTAssertNil(bench.row())
        XCTAssertNil(note.savedDraft)
        XCTAssertFalse(note.isBodyAvailable, "The discarded text cannot be saved again by a status tap")
        await note.load()
        XCTAssertEqual(note.body, "Hub text")
    }

    func testLosingEditAccessWhileTypingStillAllowsSavingOnThePhoneAndCancel() async throws {
        let bench = Bench()
        let hubNote = bench.hub.seed(Self.path, body: "Hub text")
        let note = bench.detail()
        await note.load()
        note.isEditing = true
        note.body = "Typing"
        bench.hub.setAccess(.connectionReadOnly)
        await note.load()
        XCTAssertFalse(note.canEdit)
        XCTAssertTrue(note.isEditing, "The text stays in the editor")
        XCTAssertEqual(note.body, "Typing")

        let stored = await note.save()
        XCTAssertTrue(stored)
        XCTAssertTrue(bench.hub.writes.isEmpty, "Nothing is sent to a hub that refuses edits")
        XCTAssertEqual(bench.row()?.body, "Typing")
        XCTAssertEqual(bench.row()?.baseRevision, hubNote.revision)
        XCTAssertEqual(bench.row()?.inFlight, false)
        XCTAssertFalse(note.isEditing)
        XCTAssertFalse(note.shouldPreventLeave)
        let again = await note.save()
        XCTAssertFalse(again, "Outside the editor a read-only note cannot be saved")
    }

    func testDeleteRefusesWhileThisPhoneHasAnUnsyncedDraft() async throws {
        let bench = Bench()
        bench.hub.seed(Self.path, body: "Hub text")
        try bench.draft("Phone text")
        let note = bench.detail()
        let deleted = await note.delete()
        XCTAssertFalse(deleted)
        XCTAssertEqual(bench.row()?.body, "Phone text")
        XCTAssertEqual(note.errorMessage, NotesL10n.deleteBlockedByDraft())
    }

    func testAHubReadDuringTypingKeepsTheTextAndItsBaseRevision() async throws {
        let bench = Bench()
        let first = bench.hub.seed(Self.path, body: "Hub v1")
        let note = bench.detail()
        await note.load()
        let gate = Gate()
        bench.hub.seed(Self.path, body: "Hub v2 from another device")
        bench.hub.nextReadGate = gate
        let reading = Task { await note.load() }
        await gate.waitUntilEntered()
        note.isEditing = true
        note.body = "Typed on v1"
        gate.open()
        await reading.value

        XCTAssertEqual(note.body, "Typed on v1")
        XCTAssertEqual(note.revision, first.revision)
        let saved = await note.save()
        XCTAssertFalse(saved, "Saving over the other device's edit must ask")
        XCTAssertTrue(note.hasConflict)
        XCTAssertEqual(bench.hub.note(Self.path)?.body, "Hub v2 from another device")
    }

    // MARK: - P1-23: Drafts are sent when the hub is reachable

    func testReconnectSendsDraftsOnceAndLeavesOtherHubsAlone() async throws {
        let bench = Bench()
        bench.connected = []
        try bench.draft("One", path: "one.md")
        try bench.draft("Two", path: "two.md")
        _ = try bench.outbox.enqueue(environmentID: "other-hub", path: "far.md", body: "Far", status: .doing)

        XCTAssertTrue(bench.worker.connectionsDidChange().isEmpty)
        await bench.worker.flush(environmentID: Self.env)
        XCTAssertTrue(bench.hub.writes.isEmpty, "Nothing is sent while the hub is offline")

        bench.connected = [Self.env]
        for task in bench.worker.connectionsDidChange() { await task.value }
        XCTAssertEqual(bench.hub.writes.map(\.path).sorted(), ["one.md", "two.md"])
        XCTAssertNil(bench.row("one.md"))
        XCTAssertNil(bench.row("two.md"))
        XCTAssertNotNil(bench.outbox.entry(environmentID: "other-hub", path: "far.md"))
    }

    func testAFailedDeliveryKeepsTheDraftAndRetriesOnForegroundOrReconnectOnly() async throws {
        for base in [nil, "hub-1"] as [String?] {
            let bench = Bench()
            if base != nil { bench.hub.seed(Self.path, body: "Hub text") }
            try bench.draft("Phone text", base: base)
            bench.hub.writeError = Self.offline
            for task in bench.worker.connectionsDidChange() { await task.value }

            let kept = try XCTUnwrap(bench.row())
            XCTAssertEqual(kept.body, "Phone text")
            XCTAssertEqual(kept.tags, ["ios"])
            XCTAssertEqual(kept.baseRevision, base)
            XCTAssertFalse(kept.inFlight, "A failed draft must stay sendable")
            XCTAssertFalse(kept.isConflict)
            XCTAssertEqual(bench.hub.writes.count, 1)

            XCTAssertTrue(bench.worker.connectionsDidChange().isEmpty, "Unchanged hubs are not tried again")

            bench.hub.writeError = nil
            for task in bench.worker.flushConnectedHubs() { await task.value }
            XCTAssertNil(bench.row())
            XCTAssertEqual(bench.hub.note(Self.path)?.body, "Phone text")
        }
    }

    func testFirstFlushAfterLaunchAsksAHubWhoseAccessIsUnknown() async throws {
        let bench = Bench()
        try bench.draft("Phone text")
        bench.hub.setAccess(.checking, afterProbe: .editable)
        await bench.worker.flush(environmentID: Self.env)
        XCTAssertEqual(bench.hub.probeCount, 1)
        XCTAssertNil(bench.row())

        let readOnly = Bench()
        try readOnly.draft("Phone text")
        readOnly.hub.setAccess(.connectionReadOnly)
        await readOnly.worker.flush(environmentID: Self.env)
        XCTAssertTrue(readOnly.hub.writes.isEmpty)
        XCTAssertEqual(readOnly.row()?.body, "Phone text")
        XCTAssertEqual(readOnly.worker.failureMessage(environmentID: Self.env, path: Self.path), NotesL10n.readOnlyConnectionNotice())
        readOnly.hub.setAccess(.editable)
        _ = try readOnly.outbox.revokeEnv(environmentID: Self.env, reason: .roomRevoked)
        await readOnly.worker.flush(environmentID: Self.env)
        XCTAssertTrue(readOnly.hub.writes.isEmpty, "A revoked hub gets nothing")
    }

    func testOverlappingFlushesSendADraftOnce() async throws {
        let bench = Bench()
        try bench.draft("Phone text")
        let gate = Gate()
        bench.hub.writeGate = gate
        let first = Task { await bench.worker.flush(environmentID: Self.env) }
        await gate.waitUntilEntered()
        // Another screen's worker shares the coordinator and the outbox.
        let second = NotesOutboxWorker(client: bench.hub, outbox: bench.outbox, coordinator: bench.coordinator)
        await second.flush(environmentID: Self.env)
        gate.open()
        await first.value
        XCTAssertEqual(bench.hub.writes.count, 1)
        XCTAssertNil(bench.row())
    }

    func testABackgroundConflictReachesTheOpenNoteAndKeepsTheDraft() async throws {
        let bench = Bench()
        bench.hub.seed(Self.path, body: "Hub text")
        try bench.draft("Phone text", base: "older")
        let note = bench.detail()
        await bench.worker.flush(environmentID: Self.env)
        XCTAssertEqual(bench.row()?.isConflict, true)
        XCTAssertEqual(bench.row()?.body, "Phone text")
        XCTAssertEqual(note.conflictCurrent?.body, "Hub text")
        XCTAssertEqual(note.body, "Phone text")
    }

    func testAFlushAskedForDuringAFlushRunsOneMorePass() async throws {
        let bench = Bench()
        try bench.draft("One", path: "one.md")
        _ = try bench.outbox.enqueue(environmentID: Self.env, path: "empty.md", body: "", status: .idea)
        let gate = Gate()
        bench.hub.writeGate = gate
        let first = Task { await bench.worker.flush(environmentID: Self.env) }
        await gate.waitUntilEntered()
        let second = Task { await bench.worker.flush(environmentID: Self.env, requestedPath: "empty.md") }
        let third = Task { await bench.worker.flush(environmentID: Self.env) }
        gate.open()
        await first.value
        _ = await (second.value, third.value)
        XCTAssertEqual(bench.hub.writes.map(\.path), ["one.md", "empty.md"], "Only the second pass sends the requested empty note")
        XCTAssertNil(bench.row("empty.md"))
        // The worker is idle again and accepts new work.
        try bench.draft("Two", path: "two.md")
        await bench.worker.flush(environmentID: Self.env)
        XCTAssertNil(bench.row("two.md"))
    }

    func testAConflictTooLargeToStoreLeavesTheDraftWaiting() async throws {
        let bench = Bench(backend: SmallConflictBackend())
        bench.hub.seed(Self.path, body: String(repeating: "x", count: 1_000))
        try bench.draft("Phone text", base: "older")
        await bench.worker.flush(environmentID: Self.env)
        XCTAssertEqual(bench.row()?.body, "Phone text")
        XCTAssertEqual(bench.row()?.inFlight, false)

        let note = bench.detail()
        let saved = await note.save()
        XCTAssertFalse(saved)
        XCTAssertNotNil(note.errorMessage)
        XCTAssertEqual(bench.row()?.inFlight, false)
        XCTAssertEqual(bench.row()?.body, "Phone text")
    }

    func testSavingWhileTheWorkerSendsAnOlderEditStoresItAtOnceAndDoesNotConflict() async throws {
        let bench = Bench()
        let hubNote = bench.hub.seed(Self.path, body: "Hub text")
        try bench.draft("Edit A", base: hubNote.revision)
        let note = bench.detail(editing: true)
        let gate = Gate()
        bench.hub.writeGate = gate
        let flush = Task { await bench.worker.flush(environmentID: Self.env) }
        await gate.waitUntilEntered()

        note.body = "Edit B"
        // Storing the edit updates `savedDraft`; that change is the signal, whatever order tasks run in.
        let save = Task { await note.save() }
        await withCheckedContinuation { (stored: CheckedContinuation<Void, Never>) in
            withObservationTracking { _ = note.savedDraft } onChange: { stored.resume() }
        }
        XCTAssertEqual(bench.row()?.body, "Edit B", "The edit is stored before waiting")
        XCTAssertEqual(bench.hub.writes.map(\.body), ["Edit A"], "The second write waits for the first")

        gate.open()
        await flush.value
        let saved = await save.value
        XCTAssertTrue(saved)
        XCTAssertFalse(note.hasConflict)
        XCTAssertEqual(bench.hub.writes.map(\.body), ["Edit A", "Edit B"])
        XCTAssertEqual(bench.hub.note(Self.path)?.body, "Edit B")
        XCTAssertNil(bench.row())
    }

    func testTypingContinuesOnTheNewRevisionAfterABackgroundDelivery() async throws {
        let bench = Bench()
        let hubNote = bench.hub.seed(Self.path, body: "Hub text")
        try bench.draft("Edit A", base: hubNote.revision)
        let note = bench.detail(editing: true)
        note.body = "Edit A plus typing"
        await bench.worker.flush(environmentID: Self.env)
        XCTAssertNil(note.savedDraft)
        XCTAssertEqual(note.body, "Edit A plus typing", "A delivery never replaces typing")
        XCTAssertTrue(note.isDirty)

        let saved = await note.save()
        XCTAssertTrue(saved)
        XCTAssertFalse(note.hasConflict)
        XCTAssertEqual(bench.hub.note(Self.path)?.body, "Edit A plus typing")
    }

    func testADraftTheConflictScreenIsSendingIsNotSentAgain() async throws {
        let bench = Bench()
        try bench.draft("Phone text")
        let note = bench.detail(editing: true)
        let key = NoteDeliveryKey(environmentID: Self.env, path: Self.path)
        XCTAssertTrue(bench.coordinator.tryAcquire(key), "The conflict screen holds the note while it sends")
        let sent = try bench.outbox.markInFlight(environmentID: Self.env, path: Self.path)
        note.body = "Phone text plus typing"
        let save = Task { await note.save() }
        _ = await waitUntilPolled("the typing is stored") { bench.row()?.body == "Phone text plus typing" }
        XCTAssertTrue(bench.hub.writes.isEmpty)
        // Its own acknowledgement then leaves the newer text waiting on the new revision.
        let remaining = try bench.outbox.settleDelivery(of: sent, savedRevision: "hub-9")
        XCTAssertEqual(remaining?.body, "Phone text plus typing")
        XCTAssertEqual(remaining?.baseRevision, "hub-9")
        XCTAssertEqual(remaining?.inFlight, false)
        bench.coordinator.release(key)
        let saved = await save.value
        XCTAssertTrue(saved, "The save continues once the conflict screen is done")
    }

    func testAnEmptyNewNoteIsSentOnlyWhenAskedAndNeverHidesTheHubsNote() async throws {
        let bench = Bench()
        _ = try bench.outbox.enqueue(environmentID: Self.env, path: "new.md", body: "", status: .idea)
        await bench.worker.flush(environmentID: Self.env)
        XCTAssertTrue(bench.hub.writes.isEmpty)
        let new = bench.detail("new.md")
        await new.load()
        XCTAssertNil(new.errorMessage)
        XCTAssertNotNil(new.savedDraft)
        await new.refreshAndSync()
        XCTAssertEqual(bench.hub.writes.map(\.path), ["new.md"])

        // A stale list row can add an empty draft for a note the hub already has.
        bench.hub.seed(Self.path, body: "Hub text")
        _ = try bench.outbox.enqueue(environmentID: Self.env, path: Self.path, body: "", status: .idea)
        let existing = bench.detail()
        await existing.load()
        XCTAssertEqual(existing.body, "Hub text")
        XCTAssertNil(bench.row())
    }

    func testRefreshSendsTheDraftReloadsTheNoteAndReportsAFailure() async throws {
        let bench = Bench()
        let hubNote = bench.hub.seed(Self.path, body: "Hub text")
        try bench.draft("Phone text", base: hubNote.revision)
        let note = bench.detail()
        bench.hub.writeError = Self.offline
        await note.refreshAndSync()
        XCTAssertEqual(note.errorMessage, Self.offline.localizedDescription)
        XCTAssertEqual(note.savedDraft?.body, "Phone text")

        bench.hub.writeError = nil
        await note.refreshAndSync()
        XCTAssertNil(note.errorMessage)
        XCTAssertNil(note.savedDraft)
        XCTAssertEqual(note.body, "Phone text")

        bench.hub.seed(Self.path, body: "Changed on the hub")
        await note.refreshAndSync()
        XCTAssertEqual(note.body, "Changed on the hub")

        note.isEditing = true
        note.body = "Typing"
        XCTAssertFalse(note.canRefresh)
        await note.refreshAndSync()
        XCTAssertEqual(note.body, "Typing")
    }

    func testBothNotesScreensMountTheWorkerAndCancelUsesTheSafePath() throws {
        let notes = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Notes", isDirectory: true)
        let detail = try String(contentsOf: notes.appendingPathComponent("NoteDetailView.swift"), encoding: .utf8)
        let list = try String(contentsOf: notes.appendingPathComponent("NotesRouteView.swift"), encoding: .utf8)
        XCTAssertTrue(detail.contains(".notesOutboxWorker(workspace: workspace)"))
        XCTAssertTrue(list.contains(".notesOutboxWorker(workspace: workspace)"))
        XCTAssertEqual(detail.components(separatedBy: "viewModel.cancelEditing()").count - 1, 2)
        XCTAssertEqual(detail.components(separatedBy: "viewModel.discardEdits(").count - 1, 1, "Only the confirmed discard removes a draft")
        XCTAssertEqual(detail.components(separatedBy: ".noteFileLinks(viewModel)").count - 1, 2)
        XCTAssertTrue(detail.contains("NoteLinkedThreadsView("))
    }

    // MARK: - P1-37: Note images and attachment links

    func testOnlyNoteAttachmentsResolveToAFile() {
        let file = ".attachments/0123456789abcdef.png"
        XCTAssertEqual(NoteFilePath.resolve(notePath: "a.md", source: "/" + file), file)
        XCTAssertEqual(NoteFilePath.resolve(notePath: "a.md", source: file), file)
        XCTAssertEqual(NoteFilePath.resolve(notePath: "work/a.md", source: "../" + file), file)
        XCTAssertEqual(NoteFilePath.resolve(notePath: "work/a.md", source: "/%2Eattachments/0123456789abcdef.png"), file)
        for source in [
            "https://example.com/" + file, "//example.com/" + file, "file:///" + file, "../" + file, "/.git/config", "/.attachments/../secret.md",
            "/" + file + "%0A", "/.attachments/0123456789ABCDEF.png", "/.attachments/x.png", "/.attachments/sub/0123456789abcdef.png", "other.md", "", "/.attachments/%ZZ",
        ] { XCTAssertNil(NoteFilePath.resolve(notePath: "a.md", source: source), source) }
    }

    func testLiveClientSignsAndDownloadsANoteFile() async throws {
        let (client, bridge) = try await makeLiveHub(scopes: ["orchestration:read", "orchestration:operate", "filesystem:read"])
        let bytes = Data([0x89, 0x50, 0x4E, 0x47])
        bridge.rpcResponder = { method, _ in
            guard method == "workspace_asset_url" else { return (false, nil, "unexpected \(method)") }
            return (true, #"{"assetUrl":{"relativeUrl":"/api/assets/token/0123456789abcdef.png","expiresAt":1}}"#, nil)
        }
        bridge.penHttpFetchHandler = { _, _ in PenHttpBinaryResponse(status: 200, contentType: "image/png", data: bytes) }

        let note = NoteDetailViewModel(environmentID: Self.env, path: "work/a.md", client: client, outbox: GoatNotesOutboxStore(backend: nil))
        let url = try await note.loadNoteFile("../.attachments/0123456789abcdef.png")
        XCTAssertEqual(try Data(contentsOf: url), bytes)
        XCTAssertEqual(url.pathExtension, "png")
        let call = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "workspace_asset_url" })
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON))
        XCTAssertEqual(params["cwd"] as? String, "~/.goat/notes")
        XCTAssertEqual(params["relativePath"] as? String, ".attachments/0123456789abcdef.png")
        XCTAssertNil(params["threadId"])
        XCTAssertEqual(bridge.recordedPenHttpFetches.last?.path, "/api/assets/token/0123456789abcdef.png")

        let signed = bridge.recordedRPCs.filter { $0.method == "workspace_asset_url" }.count
        await XCTAssertThrowsAsync { _ = try await client.loadNoteFile(environmentID: Self.env, path: "../.ssh/id_rsa") }
        await XCTAssertThrowsAsync { _ = try await note.loadNoteFile("/secret.md") }
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "workspace_asset_url" }.count, signed)
    }

    func testNoteFilesNeedFileAccessAndFailClosedElsewhere() async throws {
        let (client, bridge) = try await makeLiveHub(scopes: ["orchestration:read", "orchestration:operate"])
        let file = ".attachments/0123456789abcdef.png"
        do {
            _ = try await client.loadNoteFile(environmentID: Self.env, path: file); XCTFail("Expected a refusal")
        } catch {
            XCTAssertEqual(error.localizedDescription, GoatCoreError.rpcFailure(message: NotesL10n.noteFileNotPermitted()).localizedDescription)
        }
        XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "workspace_asset_url" })
        await XCTAssertThrowsAsync { _ = try await PreviewGoatCoreClient().loadNoteFile(environmentID: Self.env, path: file) }
    }

    func testTheFeedRendererAcceptsNoteAttachmentReferences() {
        let png = "/.attachments/0123456789abcdef.png", zip = "/.attachments/0123456789abcdef.zip"
        XCTAssertEqual(ThreadFeedLink.classify(png), .file(path: png, line: nil))
        XCTAssertEqual(ThreadFeedLinkTarget.resolve(path: zip, line: nil, canOpenFile: true, canLoadMedia: true), .file(path: zip, line: nil))
        let image = ThreadMarkdownImage(alt: "Chart", source: "/.attachments/0123456789abcdef.png")
        XCTAssertEqual(ThreadMediaItem.gallery([image], canLoadWorkspace: true).first?.kind, .image)
    }

    // MARK: - P1-38: Threads started from a note

    private static let threadsJSON: [[String: Any]] = [
        ["threadId": "thr-1", "host": NSNull(), "lastResult": ["runStatus": "completed", "outcome": "succeeded", "summary": "Shipped the fix"]],
        ["threadId": "thr-2", "host": "Build Mac", "lastResult": ["runStatus": "running", "outcome": NSNull()]],
        ["threadId": "thr-3", "host": "Gone", "lastResult": NSNull()],
        ["threadId": "thr-1", "host": NSNull(), "lastResult": NSNull()],
        ["host": "no id"],
    ]

    func testThreadsAreParsedFromEveryNoteShapeAndKeptWithAConflict() throws {
        let note: [String: Any] = ["path": Self.path, "title": "Standup", "body": "Text", "revision": "r1", "threads": Self.threadsJSON]
        let hub = try XCTUnwrap(LiveGoatCoreClient.parseNotesHubDocumentObject(environmentID: Self.env, fallbackPath: Self.path, obj: note))
        XCTAssertEqual(hub.threads.map(\.threadID), ["thr-1", "thr-2", "thr-3"])
        XCTAssertEqual(hub.threads[0].lastResult, .init(runStatus: "completed", outcome: "succeeded", summary: "Shipped the fix"))
        XCTAssertEqual(hub.threads[1].host, "Build Mac")
        XCTAssertNil(hub.threads[1].lastResult?.outcome)
        XCTAssertNil(hub.threads[2].lastResult)

        let restored = GoatNoteDocument.decodeRemoteNoteJSON(hub.encodeRemoteNoteJSON(), fallbackEnvironmentID: Self.env, fallbackPath: Self.path)
        XCTAssertEqual(restored?.threads, hub.threads)
        let wrapped = LiveGoatCoreClientProjections.encodeJSON(["note": note])
        let legacy = LiveGoatCoreClient.parseNoteDocument(environmentID: Self.env, path: Self.path, rawJSON: wrapped)
        XCTAssertEqual(legacy.threads, hub.threads)
    }

    func testTheOpenNoteShowsItsThreads() async throws {
        let bench = Bench()
        bench.hub.seed(Self.path, body: "Hub text", threads: GoatNoteThreadLink.parseList(Self.threadsJSON))
        let note = bench.detail()
        await note.load()
        XCTAssertEqual(note.threads.count, 3)
        note.isEditing = true
        note.body = "Edited"
        _ = await note.save()
        XCTAssertEqual(note.threads.count, 3)
    }

    func testLinkedThreadCardsShowStatusSummaryAndOnlyAKnownDestination() {
        func machine(_ id: String, _ name: String) -> MachineSummary {
            MachineSummary(id: id, name: name, transportLabel: "Pen Relay", status: .online, activeThreadCount: 0)
        }
        let machines = [machine(Self.env, "Studio"), machine("env-build", "Build Mac"), machine("t1", "Twin"), machine("t2", "Twin")]
        func card(_ link: GoatNoteThreadLink, locale: String = "en_US") -> NoteLinkedThreadPresentation {
            .make(link: link, hubEnvironmentID: Self.env, machines: machines, threads: [], locale: Locale(identifier: locale))
        }
        let links = GoatNoteThreadLink.parseList(Self.threadsJSON)

        let own = card(links[0])
        XCTAssertEqual(own.label, "Thread · This hub")
        XCTAssertEqual(own.status, "Completed", "The same word is not shown twice")
        XCTAssertEqual(own.summary, "Shipped the fix")
        XCTAssertEqual(own.destination, GoatThreadRef(environmentId: Self.env, threadId: "thr-1"))

        let remote = card(links[1])
        XCTAssertEqual(remote.status, "Running · No result reported")
        XCTAssertEqual(remote.destination, GoatThreadRef(environmentId: "env-build", threadId: "thr-2"))

        let unknown = card(links[2])
        XCTAssertEqual(unknown.status, "No result yet")
        XCTAssertNil(unknown.destination)
        XCTAssertNil(card(GoatNoteThreadLink(threadID: "thr-4", host: "Twin")).destination, "Two machines share the name")

        let korean = card(links[0], locale: "ko_KR")
        XCTAssertEqual(korean.label, "스레드 · 이 허브")
        XCTAssertEqual(korean.status, "완료")
        XCTAssertEqual(NotesL10n.runState("waiting_for-review", locale: Locale(identifier: "en_US")), "Waiting for review")
    }

    // MARK: - Helpers

    private func XCTAssertThrowsAsync(
        _ body: () async throws -> Void, file: StaticString = #filePath, line: UInt = #line
    ) async {
        do { try await body(); XCTFail("Expected an error", file: file, line: line) } catch {}
    }

    private func makeLiveHub(scopes: [String]) async throws -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.env, nodeID: "node-b22-hub", displayName: "Build22 Hub",
                remoteNoisePubB64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", relays: ["wss://relay.goat.si"], direct: [],
                hostAddress: "wss://relay.goat.si", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first(where: { $0.nodeID == "node-b22-hub" })?.socketID)
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.env, socketID: socket, state: "connected", detail: nil)], hasMore: false
        ))
        await client.waitForDrainIdle()
        bridge.emitInboundFrame(environmentID: Self.env, socketID: socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "phone_hello", "host": ["id": "node-b22-hub", "name": "Build22 Hub"], "scopes": scopes,
        ]))
        await client.waitForDrainIdle()
        return (client, bridge)
    }
}
