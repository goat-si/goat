import XCTest
@testable import GoatMobileiOSCore

/// Hook 2 (Files and Terminal lane): Terminal's "Attach output" stages captured text as a durable UTF-8 `.txt`
/// composer attachment for a thread (RN `TerminalContextSheet.tsx`, `composerImages.ts:55-82`).
final class S8P8TerminalOutputHookTests: XCTestCase {
    private var directory: URL!

    override func setUpWithError() throws {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8p8-terminal-hook-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private var draftsFileURL: URL {
        directory.appendingPathComponent("composer-drafts/drafts.json")
    }

    func testPayloadNamingAndDisplayLabelMatchRNConventions() {
        let ranged = ComposerTerminalOutputPayload(
            terminalID: "term-1",
            terminalLabel: "Terminal 1",
            text: "error: build failed",
            lineRange: 4...12
        )
        XCTAssertEqual(ranged.displayLabel, "Terminal 1 · visible lines 4–12")
        XCTAssertEqual(ranged.fileName, "terminal-1-lines-4-12.txt")

        let singleLine = ComposerTerminalOutputPayload(
            terminalID: "term-2",
            terminalLabel: "Build / CI",
            text: "exit code 1",
            lineRange: 7...7
        )
        XCTAssertEqual(singleLine.displayLabel, "Build / CI · visible lines 7–7")
        XCTAssertEqual(singleLine.fileName, "build-ci-line-7.txt")

        let unRanged = ComposerTerminalOutputPayload(
            terminalID: "default",
            terminalLabel: "  ",
            text: "hello"
        )
        XCTAssertEqual(unRanged.displayLabel, "Terminal (visible output)")
        XCTAssertEqual(unRanged.fileName, "terminal-output.txt")
    }

    @MainActor
    func testDraftStoreAttachTerminalOutputPersistsFilePreservesDraftAndSyncsMountedViewModel() async throws {
        let center = NotificationCenter()
        let scheduler = ManualDraftScheduler()
        let store = ComposerDraftStore(fileURL: draftsFileURL, scheduler: scheduler.schedule, notificationCenter: center)
        let vm = ThreadDetailViewModel(
            threadID: "thr-term",
            machineID: "mac-studio",
            client: PreviewGoatCoreClient(),
            draftStore: store,
            draftNotificationCenter: center
        )
        vm.draftText = "Please inspect this output"

        let payload = ComposerTerminalOutputPayload(
            terminalID: "term-1",
            terminalLabel: "Terminal 1",
            text: "line 1\nline 2\nFAIL: assertion",
            lineRange: 1...3
        )
        let attached = try store.attachTerminalOutput(payload, environmentID: "mac-studio", threadID: "thr-term")

        XCTAssertEqual(attached.fileName, "terminal-1-lines-1-3.txt")
        XCTAssertEqual(attached.mimeType, "text/plain;charset=utf-8")
        let fileURL = try XCTUnwrap(URL(string: attached.localURI))
        XCTAssertEqual(try String(contentsOf: fileURL, encoding: .utf8), payload.text)

        // Mounted ThreadDetailViewModel syncs the newly attached terminal output without losing draft text.
        for _ in 0..<20 where !vm.stagedAttachments.contains(where: { $0.id == attached.id }) {
            await Task.yield()
        }
        XCTAssertEqual(vm.draftText, "Please inspect this output")
        XCTAssertEqual(vm.stagedAttachments.map(\.id), [attached.id])

        // Flushing survives restart and stays scoped to this environment + thread.
        scheduler.fireAll()
        let restarted = ComposerDraftStore(fileURL: draftsFileURL, scheduler: ManualDraftScheduler().schedule)
        let restoredDraft = try XCTUnwrap(restarted.draft(for: ComposerDraftStore.key(environmentID: "mac-studio", threadID: "thr-term")))
        XCTAssertEqual(restoredDraft.text, "Please inspect this output")
        XCTAssertEqual(restoredDraft.attachmentItems.map(\.id), [attached.id])
        XCTAssertNil(restarted.draft(for: ComposerDraftStore.key(environmentID: "mac-studio", threadID: "other-thread")))
    }

    @MainActor
    func testViewModelAttachTerminalOutputWorksWithoutDraftStore() throws {
        let stagingDir = directory.appendingPathComponent("memory-staging", isDirectory: true)
        let vm = ThreadDetailViewModel(threadID: "thr-mem", machineID: "mac-studio", client: PreviewGoatCoreClient())
        let payload = ComposerTerminalOutputPayload(
            terminalID: "default",
            terminalLabel: "Shell",
            text: "swift test output"
        )

        let item = try vm.attachTerminalOutput(payload, stagingDirectory: stagingDir)
        XCTAssertEqual(item.fileName, "shell-output.txt")
        XCTAssertEqual(item.mimeType, "text/plain;charset=utf-8")
        XCTAssertEqual(vm.stagedAttachments.map(\.id), [item.id])
        let fileURL = try XCTUnwrap(URL(string: item.localURI))
        XCTAssertEqual(try String(contentsOf: fileURL, encoding: .utf8), "swift test output")
    }

    func testAttachTerminalOutputEnforcesEmptyCharacterAndAttachmentLimits() throws {
        let store = ComposerDraftStore(fileURL: draftsFileURL, scheduler: ManualDraftScheduler().schedule)

        XCTAssertThrowsError(
            try store.attachTerminalOutput(
                ComposerTerminalOutputPayload(text: "   \n\t "),
                environmentID: "mac-studio",
                threadID: "thr-limits"
            )
        ) { error in
            XCTAssertEqual(error as? ComposerTerminalOutputError, .emptyOutput)
        }

        let oversized = String(repeating: "a", count: ComposerTerminalOutputPayload.maxCharacters + 1)
        XCTAssertThrowsError(
            try store.attachTerminalOutput(
                ComposerTerminalOutputPayload(text: oversized),
                environmentID: "mac-studio",
                threadID: "thr-limits"
            )
        ) { error in
            XCTAssertEqual(
                error as? ComposerTerminalOutputError,
                .exceedsCharacterLimit(max: ComposerTerminalOutputPayload.maxCharacters)
            )
        }

        let key = ComposerDraftStore.key(environmentID: "mac-studio", threadID: "thr-full")
        let fullAttachments = (0..<ComposerAttachmentMenuModel.maxAttachments).map { idx in
            ComposerAttachmentItem(
                id: "existing-\(idx)",
                fileName: "f\(idx).txt",
                mimeType: "text/plain",
                sizeLabel: "1 B",
                localURI: "file:///tmp/f\(idx).txt"
            )
        }
        store.setDraft("full", attachments: fullAttachments, for: key)

        XCTAssertThrowsError(
            try store.attachTerminalOutput(
                ComposerTerminalOutputPayload(text: "one too many"),
                environmentID: "mac-studio",
                threadID: "thr-full"
            )
        ) { error in
            XCTAssertEqual(
                error as? ComposerTerminalOutputError,
                .attachmentLimitReached(max: ComposerAttachmentMenuModel.maxAttachments)
            )
        }
    }
}
