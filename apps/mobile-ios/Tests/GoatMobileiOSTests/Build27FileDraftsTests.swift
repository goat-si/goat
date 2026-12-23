import XCTest
@testable import GoatMobileiOSCore

/// Build 27 (audit P3-B1): unsaved text of a file outlives the app, together with the version it started from.
@MainActor
final class Build27FileDraftsTests: XCTestCase {
    private static let scope = FilesScope(environmentId: "env-1", threadId: "thr-1", cwd: "/work/repo")
    private let folder = FileManager.default.temporaryDirectory.appendingPathComponent("file-drafts-\(UUID().uuidString)", isDirectory: true)

    override func tearDown() async throws { try? FileManager.default.removeItem(at: folder) }

    /// The app after a restart: nothing in memory, the folder as it was left.
    private func restarted() -> FileDraftStore { FileDraftStore(folder: folder) }
    private var records: [URL] {
        (FileManager.default.enumerator(at: folder, includingPropertiesForKeys: nil)?.allObjects as? [URL] ?? []).filter { $0.pathExtension == "json" }
    }
    private var filesOnDisk: Int { records.count }

    /// A computer with one file. A write has to name the version it replaces, as `write_file.rs` asks.
    private final class Computer: @unchecked Sendable {
        private let lock = NSLock()
        private var text = "one\ntwo", revision = 1, losesAnswer = false
        var contents: String { lock.withLock { text } }
        func change(_ new: String) { lock.withLock { text = new; revision += 1 } }
        func loseNextAnswer() { lock.withLock { losesAnswer = true } }

        func answer(_ method: String, _ raw: String) -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?) {
            let params = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
            return lock.withLock {
                switch method {
                case "workspace_list_entries":
                    return (true, #"{"workspaceListing":{"entries":[{"path":"notes.txt","name":"notes.txt","kind":"file"}]}}"#, nil, nil)
                case "workspace_read_file":
                    return (true, LiveGoatCoreClientProjections.encodeJSON(["workspaceFile": [
                        "relativePath": "notes.txt", "contents": text, "byteLength": text.utf8.count, "truncated": false, "version": "v\(revision)",
                        "textFormat": ["encoding": "utf-8", "bom": false, "lineEnding": "crlf"],
                    ] as [String: Any]]), nil, nil)
                case "workspace_write_file":
                    guard params["expectedVersion"] as? String == "v\(revision)" else { return (false, nil, "changed_on_disk", "The file changed on disk.") }
                    text = params["contents"] as? String ?? ""
                    revision += 1
                    if losesAnswer { losesAnswer = false; return (false, nil, nil, "The connection was lost.") }
                    return (true, #"{"workspaceFileWritten":{"relativePath":"notes.txt","version":"v\#(revision)"}}"#, nil, nil)
                default: return (true, "{}", nil, nil)
                }
            }
        }
    }

    private func open(_ computer: Computer, _ drafts: FileDraftStore, scope: FilesScope? = nil) async throws -> FileScreenViewModel {
        let (client, bridge, _) = try await Build22GitWorktreesFilesTests.makeClient()
        bridge.rpcStructuredResponder = { computer.answer($0, $1) }
        let model = FileScreenViewModel(
            scope: scope ?? Self.scope, client: client, path: "notes.txt", line: nil,
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()), drafts: drafts
        )
        await model.loadWriteAccess()
        await model.load()
        return model
    }

    private func type(_ text: String, on computer: Computer, _ drafts: FileDraftStore) async throws -> FileScreenViewModel {
        let screen = try await open(computer, drafts)
        screen.beginEditing()
        try XCTUnwrap(screen.editor).draft = text
        return screen
    }

    func testUnsavedTextSurvivesARestart() async throws {
        let computer = Computer(), before = FileDraftStore(folder: folder)
        _ = try await type("one\nmine", on: computer, before)
        before.flush()
        let screen = try await open(computer, restarted())
        let editor = try XCTUnwrap(screen.editor, "the editor is open again")
        XCTAssertEqual(editor.draft, "one\nmine")
        XCTAssertEqual(editor.version, "v1")
        XCTAssertTrue(editor.isDirty)
        XCTAssertEqual(screen.mode, .source)
        await screen.saveEdits()
        XCTAssertNil(screen.editor)
        XCTAssertEqual(computer.contents, "one\nmine")
        do { let screen = try await open(computer, restarted()); XCTAssertNil(screen.editor, "a saved text is not kept") }
    }

    func testAFileThatChangedMeanwhileIsNotOverwritten() async throws {
        let computer = Computer(), before = FileDraftStore(folder: folder)
        _ = try await type("mine", on: computer, before)
        before.flush()
        computer.change("theirs")
        let screen = try await open(computer, restarted())
        await screen.saveEdits()
        XCTAssertEqual(screen.editor?.conflict, .changed, "the save names the version the text started from")
        XCTAssertEqual(screen.editor?.draft, "mine")
        XCTAssertEqual(computer.contents, "theirs")
    }

    func testTextIsKeptWithoutLeavingTheApp() async throws {
        let computer = Computer(), before = FileDraftStore(folder: folder)
        _ = try await type("mine", on: computer, before)
        for _ in 0..<300 where filesOnDisk == 0 { try await Task.sleep(for: .milliseconds(10)) }
        let screen = try await open(computer, restarted())
        XCTAssertEqual(screen.editor?.draft, "mine")
    }

    func testDiscardedOrUndoneTextIsGone() async throws {
        let computer = Computer(), before = FileDraftStore(folder: folder)
        let screen = try await type("mine", on: computer, before)
        before.flush()
        XCTAssertEqual(filesOnDisk, 1)
        screen.editor?.draft = "one\ntwo"
        before.flush()
        XCTAssertEqual(filesOnDisk, 0, "typed back to what it was")
        screen.editor?.draft = "mine again"
        before.flush()
        XCTAssertEqual(filesOnDisk, 1)
        screen.discardEdits()
        before.flush()
        XCTAssertEqual(filesOnDisk, 0)
        do { let screen = try await open(computer, restarted()); XCTAssertNil(screen.editor) }
    }

    func testASaveWhoseAnswerGotLostWithTheAppIsNoConflict() async throws {
        let computer = Computer(), before = FileDraftStore(folder: folder)
        let screen = try await type("mine", on: computer, before)
        before.flush()
        computer.loseNextAnswer()
        await screen.saveEdits()
        XCTAssertNotNil(screen.editor)
        let after = restarted(), again = try await open(computer, after)
        await again.saveEdits()
        after.flush()
        XCTAssertNil(again.editor?.conflict)
        XCTAssertNil(again.editor, "the computer has this text already")
        XCTAssertEqual(filesOnDisk, 0)
    }

    func testTextTypedDuringASaveStartsFromTheSavedVersion() async throws {
        let computer = Computer(), before = FileDraftStore(folder: folder)
        let screen = try await type("mine", on: computer, before), editor = try XCTUnwrap(screen.editor)
        let save = Task { await screen.saveEdits() }
        while !editor.isSaving { await Task.yield() }
        editor.draft = "mine and more"
        await save.value
        before.flush()
        let again = try await open(computer, restarted())
        XCTAssertEqual(again.editor?.draft, "mine and more")
        XCTAssertEqual(again.editor?.version, "v2")
        await again.saveEdits()
        XCTAssertEqual(computer.contents, "mine and more")
    }

    func testEachFileHasItsOwnTextAndARemovedComputerLeavesNone() async throws {
        let computer = Computer(), before = FileDraftStore(folder: folder)
        let other = FilesScope(environmentId: "env-1", threadId: "thr-2", cwd: "/work/repo")
        _ = try await type("mine", on: computer, before)
        before.flush()
        do { let screen = try await open(computer, restarted(), scope: other); XCTAssertNil(screen.editor, "another thread's workspace") }
        restarted().removeDrafts(environmentID: "env-2")
        do { let screen = try await open(computer, restarted()); XCTAssertNotNil(screen.editor) }
        restarted().removeDrafts(environmentID: "env-1")
        do { let screen = try await open(computer, restarted()); XCTAssertNil(screen.editor) }
    }

    func testADamagedRecordOpensTheFileAsItIs() async throws {
        let computer = Computer(), before = FileDraftStore(folder: folder)
        _ = try await type("mine", on: computer, before)
        before.flush()
        XCTAssertEqual(filesOnDisk, 1)
        for record in records { try Data("{".utf8).write(to: record) }
        let screen = try await open(computer, restarted())
        XCTAssertNil(screen.editor)
        XCTAssertTrue(screen.canEdit)
        restarted().removeDrafts(environmentID: "env-1")
        XCTAssertEqual(filesOnDisk, 0, "it goes with its computer")
    }
}
