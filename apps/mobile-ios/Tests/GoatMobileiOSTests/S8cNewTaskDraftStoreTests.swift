import XCTest
@testable import GoatMobileiOSCore

final class S8cNewTaskDraftStoreTests: XCTestCase {
    private var directory: URL!
    override func setUpWithError() throws {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }
    override func tearDownWithError() throws { try? FileManager.default.removeItem(at: directory) }
    private var file: URL { directory.appendingPathComponent("new-task-drafts/drafts.json") }
    private func store() -> NewTaskDraftStore { NewTaskDraftStore(fileURL: file, scheduler: ManualDraftScheduler().schedule) }

    func testRestartRetargetAndSubmission() throws {
        let source = directory.appendingPathComponent("a.txt")
        try Data("bytes".utf8).write(to: source)
        let item = ComposerAttachmentItem(id: "a", fileName: "a.txt", mimeType: "text/plain", sizeLabel: "5 B", localURI: source.absoluteString)
        let config = NewTaskStoredConfiguration(ComposerConfiguration(modelID: "m", optionSelections: [.init(id: "x", value: .bool(true)), .init(id: "y", value: .string("s"))]))
        let s = store()
        s.update("one") { $0.text = "hello"; $0.attachments = [ComposerDraftRecord.Attachment(item)]; $0.environmentId = "e"; $0.projectId = "p"; $0.workspace = .init(mode: .worktree, branch: .init(name: "main")); $0.configuration = config }
        s.update("two") { $0.text = "other" }
        s.setStickyConfiguration(config)
        s.setLastThreadProject(.init(environmentId: "e", projectId: "p"))
        try s.flushNow()
        let restored = store()
        XCTAssertEqual(restored.record("one")?.text, "hello")
        XCTAssertEqual(restored.record("two")?.text, "other")
        XCTAssertEqual(restored.record("one")?.configuration, config)
        XCTAssertEqual(restored.record("one")?.workspace.branch?.name, "main")
        XCTAssertEqual(restored.lastThreadProject?.projectId, "p")
        XCTAssertEqual(restored.stickyConfiguration, config)
        let uri = try XCTUnwrap(restored.record("one")?.attachments.first?.localURI)
        XCTAssertEqual(try Data(contentsOf: XCTUnwrap(URL(string: uri))), Data("bytes".utf8))
        let revision = try XCTUnwrap(restored.record("one")?.revision)
        restored.retarget("one", environmentId: "e2", projectId: "p2")
        XCTAssertEqual(restored.record("one")?.text, "hello")
        XCTAssertNil(restored.record("one")?.workspace.branch)
        XCTAssertGreaterThan(try XCTUnwrap(restored.record("one")?.revision), revision)
        let pending = try restored.beginSubmission("one", threadId: "t", commandId: "c", messageId: "m", createdAt: Date(timeIntervalSince1970: 10.125))
        XCTAssertEqual(store().record("one")?.pendingSubmission, pending)
        restored.update("one") { $0.text = "newer" }
        restored.completeSubmission("one", messageId: "m")
        XCTAssertEqual(store().record("one")?.text, "newer")
        XCTAssertNil(store().record("one")?.pendingSubmission)
        _ = try restored.beginSubmission("one", threadId: "t2", commandId: "c2", messageId: "m2", createdAt: Date())
        restored.completeSubmission("one", messageId: "m2")
        XCTAssertNil(store().record("one"))
        XCTAssertFalse(FileManager.default.fileExists(atPath: try XCTUnwrap(URL(string: uri)).path))
        XCTAssertEqual(store().record("two")?.text, "other")
    }

    func testDebounceAndCrashBeforeEnqueue() throws {
        let scheduler = ManualDraftScheduler()
        let s = NewTaskDraftStore(fileURL: file, scheduler: scheduler.schedule)
        s.update("a") { $0.text = "first" }
        s.update("a") { $0.text = "second" }
        XCTAssertEqual(scheduler.pendingCount, 1)
        XCTAssertNil(store().record("a"))
        scheduler.fireAll()
        XCTAssertEqual(store().record("a")?.text, "second")
        _ = try s.beginSubmission("a", threadId: "t", commandId: "c", messageId: "m", createdAt: Date())
        XCTAssertEqual(store().record("a")?.pendingSubmission?.messageId, "m")
    }

    func testQuarantineAndUnreadableFile() throws {
        let s = store(); s.update("good") { $0.text = "safe" }; try s.flushNow()
        var object = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any])
        var drafts = try XCTUnwrap(object["drafts"] as? [String: Any]); drafts["bad"] = ["text": 42]; object["drafts"] = drafts
        try JSONSerialization.data(withJSONObject: object).write(to: file)
        let restored = store()
        XCTAssertEqual(restored.record("good")?.text, "safe")
        XCTAssertEqual(restored.quarantinedDraftIDs, ["bad"])
        XCTAssertNotNil(restored.lastWriteError)
        try restored.flushNow()
        let saved = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any])
        XCTAssertNotNil((saved["quarantine"] as? [String: Any])?["bad"])
        try Data("not json".utf8).write(to: file)
        let broken = store(); XCTAssertTrue(broken.hydrationFailed)
        broken.update("x") { $0.text = "lost" }
        XCTAssertThrowsError(try broken.flushNow())
        XCTAssertEqual(try Data(contentsOf: file), Data("not json".utf8))
    }
}
