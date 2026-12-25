import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 33, P1-2 and P2-10: typing in a note survives leaving it and the end of the app, and a failed reconnect says so.
@MainActor
final class Build33NoteTypingTests: XCTestCase {
    private nonisolated static let env = "studio", path = "standup.md"

    private final class Hub: GoatCoreClientForwarding, @unchecked Sendable {
        let base = PreviewGoatCoreClient()
        private let lock = NSLock()
        private var _note = GoatNoteDocument(environmentID: env, path: path, title: "Standup", body: "Hub text", status: .idea, revision: "1")
        private var _isEditable = true, _bases: [String?] = [], _reconnectError: (any Error)?
        var note: GoatNoteDocument { get { lock.withLock { _note } } set { lock.withLock { _note = newValue } } }
        var isEditable: Bool { get { lock.withLock { _isEditable } } set { lock.withLock { _isEditable = newValue } } }
        var bases: [String?] { lock.withLock { _bases } }
        var reconnectError: (any Error)? { get { lock.withLock { _reconnectError } } set { lock.withLock { _reconnectError = newValue } } }

        func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }
        var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
        func canEditNotes(environmentID: String) -> Bool { isEditable }
        func notesAccessState(environmentID: String) -> NotesHubAccessState { isEditable ? .editable : .checking }
        func readNote(environmentID: String, path: String) async throws -> GoatNoteDocument { note }
        func reconnectMachine(id: String) async throws -> MachineSummary {
            if let reconnectError { throw reconnectError }
            return try await base.reconnectMachine(id: id)
        }

        func change(_ body: String, revision: String) {
            note = GoatNoteDocument(environmentID: Build33NoteTypingTests.env, path: Build33NoteTypingTests.path, title: "Standup", body: body, status: .idea, revision: revision)
        }

        func writeNote(environmentID: String, path: String, body: String, status: GoatNoteStatus, baseRevision: String?) async throws -> GoatNoteWriteOutcome {
            lock.withLock { _bases.append(baseRevision) }
            guard note.revision == baseRevision else { return .conflict(current: note) }
            change(body, revision: "saved")
            return .saved(note)
        }
    }

    private let folder = FileManager.default.temporaryDirectory.appendingPathComponent("b33-typing-\(UUID().uuidString)", isDirectory: true)
    private let hub = Hub()
    private let outbox = GoatNotesOutboxStore(backend: nil)
    private lazy var typing = store()

    override func tearDown() async throws { try? FileManager.default.removeItem(at: folder) }

    /// A second store on the same folder is what the next run of the app has.
    private func store() -> NoteTypingStore { NoteTypingStore(folder: folder, delay: .zero) }

    private func open(_ typing: NoteTypingStore) -> NoteDetailViewModel {
        NoteDetailViewModel(
            environmentID: Self.env, path: Self.path, client: hub, outbox: outbox, coordinator: NotesDeliveryCoordinator(), typing: typing
        )
    }

    private func type(_ text: String, status: GoatNoteStatus = .idea) async -> NoteDetailViewModel {
        let note = open(typing)
        await note.load()
        note.isEditing = true
        note.body = text
        note.status = status
        return note
    }

    // MARK: Typing comes back

    func testTypingComesBackInTheSameRunOfTheApp() async {
        _ = await type("Half a thought", status: .doing)
        let again = open(typing)
        XCTAssertTrue(again.isEditing)
        XCTAssertEqual(again.body, "Half a thought")
        XCTAssertEqual(again.status, .doing)
        await again.load()
        XCTAssertEqual(again.body, "Half a thought", "reading the hub leaves it alone")
        XCTAssertNil(outbox.entry(environmentID: Self.env, path: Self.path), "nothing is sent without Save")
    }

    /// Nobody told the app that it would end.
    func testTypingComesBackAfterTheAppWasEnded() async throws {
        _ = await type("Half a thought")
        await typing.writing?.value
        typing.flush()
        hub.isEditable = false
        let again = open(store())
        XCTAssertTrue(again.isEditing, "also before the hub has said that it takes edits")
        XCTAssertEqual(again.body, "Half a thought")
        hub.isEditable = true
        await again.load()
        let saved = await again.save()
        XCTAssertTrue(saved)
        XCTAssertEqual(hub.note.body, "Half a thought")
        XCTAssertEqual(hub.bases, ["1"])
    }

    func testGoingToTheBackgroundWritesAtOnce() async {
        typing = NoteTypingStore(folder: folder, delay: .seconds(3600))
        _ = await type("Half a thought")
        XCTAssertNil(store().record(for: NoteDeliveryKey(environmentID: Self.env, path: Self.path)))
        typing.flush()
        XCTAssertEqual(open(store()).body, "Half a thought")
    }

    func testTypingOverAChangedHubIsAConflict() async {
        _ = await type("Mine")
        hub.change("Theirs", revision: "2")
        let again = open(typing)
        await again.load()
        let saved = await again.save()
        XCTAssertFalse(saved)
        XCTAssertEqual(hub.note.body, "Theirs")
        XCTAssertEqual(again.conflictCurrent?.body, "Theirs")
        XCTAssertEqual(again.body, "Mine")
    }

    /// The hub took this phone's earlier edit between the two visits: same text, newer revision.
    func testTypingContinuesOnThePhonesOwnDeliveredEdit() async {
        _ = await type("Hub text and more")
        hub.change("Hub text", revision: "2")
        let again = open(typing)
        await again.load()
        let saved = await again.save()
        XCTAssertTrue(saved)
        XCTAssertEqual(hub.note.body, "Hub text and more")
    }

    func testSaveCancelAndUndoingByHandClearTheKeptText() async {
        let key = NoteDeliveryKey(environmentID: Self.env, path: Self.path)
        let endings: [(String, (NoteDetailViewModel) async -> Void)] = [
            ("save", { _ = await $0.save() }), ("cancel", { $0.cancelEditing() }), ("undo", { $0.body = self.hub.note.body }),
        ]
        for (name, end) in endings {
            let note = await type("Typed before \(name)")
            typing.flush()
            XCTAssertNotNil(typing.record(for: key), name)
            await end(note)
            typing.flush()
            XCTAssertNil(typing.record(for: key), name)
            XCTAssertNil(store().record(for: key), name)
            XCTAssertFalse(open(store()).isEditing, name)
        }
    }

    func testAKeyIsNotWrittenToTheDisk() async {
        let key = "sk-" + ["Ab3De5Gh", "7Jk9Mn2P", "q4Rs6Tu8"].joined()
        let note = await type("Use \(key)")
        XCTAssertTrue(note.storeTypingBeforeLeaving())
        XCTAssertEqual(open(typing).body, "Use \(key)")
        XCTAssertFalse(open(store()).isEditing)
    }

    /// Review round 2: the disk was full for a moment, and nothing was typed after that.
    func testAFailedWriteIsMadeAgain() async throws {
        try Data().write(to: folder)
        let note = await type("Half a thought")
        await typing.writing?.value
        typing.flush()
        try FileManager.default.removeItem(at: folder)
        // The failure comes back to the main actor in a task of its own.
        for _ in 0..<1000 where !typing.isWaitingToWrite { await Task.yield() }
        typing.flush()
        XCTAssertEqual(open(store()).body, "Half a thought")
        withExtendedLifetime(note) {}
    }

    /// What the app builds for the route, not a model with a store of the test.
    func testTheNoteScreenOfTheAppKeepsTyping() {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient())
        let note = NoteDetailRouteScreen.makeViewModel(environmentID: "b33-env", path: "b33.md", workspace: workspace)
        XCTAssertTrue(note.typing === NoteTypingStore.shared)
    }

    func testARemovedComputerTakesItsTypingAlong() async {
        _ = await type("Half a thought")
        typing.flush()
        typing.removeAll(environmentID: Self.env)
        XCTAssertFalse(open(typing).isEditing)
        XCTAssertFalse(open(store()).isEditing)
    }

    // MARK: Leaving

    private func navigator(showing note: NoteDetailViewModel) -> GoatNavigator {
        let registry = GoatDestinationRegistry()
        for name: GoatRouteName in [.thread, .note, .notes] { registry.register(name) { _ in Text(name.rawValue) } }
        let navigator = GoatNavigator(registry: registry, effects: .none, onUnregisteredRoute: { XCTFail("\($0)") })
        let route = GoatRoute.note(environmentId: Self.env, path: Self.path)
        navigator.path = [.notes, route]
        NoteDetailRouteScreen.storeBeforeLeaving(note, navigator: navigator)
        return navigator
    }

    private let thread = GoatRoute.thread(.existing(GoatThreadRef(environmentId: "studio", threadId: "thr_1")))

    /// A notification, a tab and Back all pass here. The debounce has not run when the app is ended right after.
    func testEveryWayOutStoresTheTypingFirst() async {
        typing = NoteTypingStore(folder: folder, delay: .seconds(3600))
        let ways: [(String, (GoatNavigator) -> Void)] = [
            ("notification", { $0.selectDetail(self.thread) }), ("tab", { $0.selectTab(.inbox) }), ("back", { $0.goBack() }),
            ("list", { $0.popToWorkspace() }),
        ]
        for (name, leave) in ways {
            let note = await type("Typed before \(name)")
            let navigator = navigator(showing: note)
            // The screen keeps the note alive until it is gone.
            withExtendedLifetime(note) { leave(navigator) }
            XCTAssertFalse(navigator.path.contains { $0.name == .note }, name)
            XCTAssertEqual(open(store()).body, "Typed before \(name)", name)
        }
    }

    func testAPageOnTopDoesNotCountAsLeaving() async {
        typing = NoteTypingStore(folder: folder, delay: .seconds(3600))
        let note = await type("Half a thought")
        let navigator = navigator(showing: note)
        navigator.navigate(thread)
        XCTAssertEqual(navigator.path.count, 3)
        XCTAssertFalse(open(store()).isEditing)
    }

    func testANoteThatCannotBeStoredStaysOnScreen() async throws {
        // A file stands where the folder belongs, so nothing can be written.
        try Data().write(to: folder)
        let note = await type("Half a thought")
        let navigator = navigator(showing: note)
        XCTAssertFalse(navigator.selectDetail(thread))
        XCTAssertFalse(navigator.selectTab(.inbox))
        XCTAssertEqual(navigator.path.last?.name, .note)
        XCTAssertEqual(note.body, "Half a thought")
        XCTAssertNotNil(note.errorMessage)
        note.cancelEditing()
        XCTAssertTrue(navigator.selectDetail(thread), "Cancel is the way out")
    }

    /// Review round 1, P3: the note is open twice. The upper page saved, and leaving the lower one must not bring its text back.
    func testLeavingAnOlderPageDoesNotBringSavedTextBack() async {
        let lower = await type("First words")
        let upper = open(typing)
        upper.body = "First words, finished"
        let saved = await upper.save()
        XCTAssertTrue(saved)
        XCTAssertTrue(lower.storeTypingBeforeLeaving())
        let again = open(typing)
        await again.load()
        XCTAssertFalse(again.isEditing)
        XCTAssertEqual(again.body, "First words, finished")
        XCTAssertFalse(open(store()).isEditing)
        withExtendedLifetime(lower) {}
    }

    func testAClosedNoteIsNotAskedAgain() async {
        var note: NoteDetailViewModel? = await type("Half a thought")
        let navigator = navigator(showing: note!)
        note = nil
        XCTAssertTrue(navigator.selectDetail(thread))
    }

    // MARK: Reconnect in New Task

    func testAFailedReconnectIsShown() async {
        let drafts = NewTaskDraftStore(fileURL: folder.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        let flow = NewTaskFlowStore(client: hub, store: drafts)
        hub.reconnectError = GoatCoreError.rpcFailure(message: "Machine is not paired.")
        await flow.reconnect(environmentId: "mac-studio")
        XCTAssertEqual(flow.alert, NewTaskFlowAlert(title: NewTaskReconnectCopy.failedTitle(), message: "Machine is not paired."))
        XCTAssertNotNil(flow.context, "the list is read again")
        XCTAssertEqual(NewTaskReconnectCopy.failedTitle(locale: Locale(identifier: "ko")), "다시 연결하지 못했습니다")

        flow.alert = nil
        hub.reconnectError = CancellationError()
        await flow.reconnect(environmentId: "mac-studio")
        XCTAssertNil(flow.alert)
        hub.reconnectError = nil
        await flow.reconnect(environmentId: "mac-studio")
        XCTAssertNil(flow.alert)
    }
}
