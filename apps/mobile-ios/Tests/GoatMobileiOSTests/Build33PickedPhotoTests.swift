import UniformTypeIdentifiers
import XCTest
@testable import GoatMobileiOSCore

/// Build 33, P1-1 and P1-3: a photo that is still on its way from iCloud belongs to the message, and to the chat it was picked in.
@MainActor
final class Build33PickedPhotoTests: XCTestCase {
    /// A library whose files arrive when the test says so.
    @MainActor
    private final class SlowLibrary {
        private var waiting: [String: CheckedContinuation<URL?, any Error>] = [:]
        private var asked: [String: CheckedContinuation<Void, Never>] = [:]
        private(set) var given: [URL] = []

        func pick(_ name: String, isVideo: Bool = false) -> ComposerPickedFile {
            ComposerPickedFile(isVideo: isVideo) {
                try await withCheckedThrowingContinuation {
                    self.waiting[name] = $0
                    self.asked.removeValue(forKey: name)?.resume()
                }
            }
        }

        func untilAsked(for name: String) async {
            if waiting[name] == nil { await withCheckedContinuation { asked[name] = $0 } }
        }

        func arrive(_ name: String) async throws {
            await untilAsked(for: name)
            let url = FileManager.default.temporaryDirectory.appendingPathComponent("b33-\(UUID().uuidString).txt")
            try Data(name.utf8).write(to: url)
            given.append(url)
            waiting.removeValue(forKey: name)?.resume(returning: url)
        }

        func fail(_ name: String, _ error: (any Error)?) async {
            await untilAsked(for: name)
            let copy = waiting.removeValue(forKey: name)
            if let error { copy?.resume(throwing: error) } else { copy?.resume(returning: nil) }
        }
    }

    private struct NotDownloaded: LocalizedError { var errorDescription: String? { "The photo could not be downloaded." } }

    private let library = SlowLibrary()

    private func thread() async -> ThreadDetailViewModel {
        let model = ThreadDetailViewModel(
            threadID: "thr-ios-scaffold", machineID: "mac-studio", client: PreviewGoatCoreClient().settlingPendingQuestions()
        )
        await model.load()
        model.draftText = "Look at this"
        XCTAssertTrue(model.canSendDraft)
        return model
    }

    private func words(of item: ComposerAttachmentItem) throws -> String {
        try String(contentsOf: XCTUnwrap(URL(string: item.localURI)), encoding: .utf8)
    }

    // MARK: Threads

    func testAFailedPhotoIsNamedAlsoWhenTheNextOneArrives() async throws {
        let model = await thread()
        let copying = model.importPickedFiles([library.pick("lost"), library.pick("empty"), library.pick("kept")])
        await library.fail("lost", NotDownloaded())
        await library.fail("empty", nil)
        XCTAssertFalse(model.canSendDraft, "one more is on its way")
        try await library.arrive("kept")
        await copying?.value
        XCTAssertEqual(try model.stagedAttachments.map(words), ["kept"])
        XCTAssertEqual(model.sendErrorMessage, "The photo could not be downloaded.")
        XCTAssertTrue(model.canSendDraft)
    }

    /// Review round 2: the copy is here and is being read or made smaller when the person removes it.
    func testAPhotoRemovedInTheLastStepStaysRemoved() async throws {
        let model = await thread()
        let staged = FileManager.default.temporaryDirectory.appendingPathComponent("b33-late-\(UUID().uuidString).txt")
        try Data("late".utf8).write(to: staged)
        defer { try? FileManager.default.removeItem(at: staged) }
        await model.stageImportedFileURLsAsync([staged], isWanted: { false })
        XCTAssertEqual(model.stagedAttachments, [])
        XCTAssertTrue(model.canSendDraft)

        let bot = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        await bot.stagePicked(staged, in: bot.openAttachmentHome, isWanted: { false })
        XCTAssertEqual(bot.attachments, [])
        XCTAssertNil(bot.attachmentAlert)

        let imports = ComposerAttachmentImports()
        var answers: [Bool] = []
        let copying = imports.start([library.pick("photo")]) { _, isWanted in
            answers.append(isWanted())
            imports.cancel(imports.items[0].id)
            answers.append(isWanted())
        }
        try await library.arrive("photo")
        await copying.value
        XCTAssertEqual(answers, [true, false])
    }

    // MARK: The copy itself

    func testCancellingADownloadThatNeverAnswersReturns() async throws {
        let provider = NSItemProvider()
        let started = expectation(description: "the library was asked")
        provider.registerFileRepresentation(forTypeIdentifier: UTType.jpeg.identifier, fileOptions: [], visibility: .all) { _ in
            started.fulfill()
            return Progress(totalUnitCount: 1)
        }
        let copy = Task { try await ComposerAttachmentPickers.copyPickerItemToTemp(provider) }
        await fulfillment(of: [started], timeout: 10)
        copy.cancel()
        let result = await copy.result
        XCTAssertThrowsError(try result.get())
    }

    // MARK: Bot Chat

    /// The chat changes while the photo is still on its way. It neither blocks nor joins the other chat.
    func testALatePhotoGoesToTheChatItWasPickedIn() async throws {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        let copying = model.importPickedFiles([library.pick("early"), library.pick("late")])
        model.selectChat("chat-release")
        model.composerText = "Another chat"
        XCTAssertEqual(model.pendingAttachmentImports, [])
        XCTAssertTrue(model.canSubmit, "the other chat does not wait")
        try await library.arrive("early")
        await library.untilAsked(for: "late")
        XCTAssertTrue(model.attachments.isEmpty)

        model.selectChat("chat-main")
        XCTAssertEqual(try model.attachments.map(words), ["early"])
        XCTAssertEqual(model.pendingAttachmentImports.count, 1)
        XCTAssertFalse(model.canSubmit, "its own chat waits again")
        try await library.arrive("late")
        await copying?.value
        XCTAssertEqual(try model.attachments.map(words), ["early", "late"])
        await GoatBotFullTestHarness.settle(model)
    }

    private func photo(_ id: String) -> ComposerAttachmentItem {
        ComposerAttachmentItem(id: id, fileName: "\(id).jpg", mimeType: "image/jpeg", sizeLabel: "1 KB", localURI: "file:///none/\(id).jpg")
    }

    /// The bot is another one before the chat changes. The files still belong to the first bot's chat.
    func testPhotosStayWithTheirBot() async throws {
        let bots = ["main", "ops"].map { id in
            GoatBotFullBot(
                id: "env::\(id)", name: id, machineName: "Studio", machineID: "env", isConnected: true,
                chats: [GoatBotChat(id: "thr_\(id)", title: id)], chatTabsSupported: true, isMain: id == "main"
            )
        }
        let model = GoatBotFullViewModel(service: ScriptedGoatBotService(bots: bots))
        await model.start()
        await GoatBotFullTestHarness.settle(model)
        model.attachments = [photo("main")]
        model.open(botID: "env::ops")
        XCTAssertEqual(model.attachments, [])
        model.attachments = [photo("ops")]
        model.open(botID: "env::main")
        XCTAssertEqual(model.attachments, [photo("main")])
        model.open(botID: "env::ops")
        XCTAssertEqual(model.attachments, [photo("ops")])
        await GoatBotFullTestHarness.settle(model)
        model.cancelAllTasks()
    }

    /// Review round 1, P2-1: the list of bots arrives without this bot, and a later one has it again.
    func testABotThatLeavesTheListForAMomentKeepsItsFiles() async throws {
        let bot = try XCTUnwrap(GoatBotFullFixtures.bots.first)
        let model = GoatBotFullViewModel(service: ScriptedGoatBotService(bots: []))
        model.bot = bot
        model.chats = bot.chats
        model.chatID = bot.chats.first?.id
        model.stageData(Data("staged".utf8), fileName: "a.txt", mimeType: "text/plain", failureTitle: GoatBotChatCopy.attachFailed)
        let copying = model.importPickedFiles([library.pick("photo")])
        let cameraOpened = model.generation
        await model.start()
        XCTAssertNil(model.bot)
        XCTAssertEqual(model.attachments, [])
        model.stageData(
            Data("camera".utf8), fileName: "b.txt", mimeType: "text/plain", failureTitle: GoatBotChatCopy.takePhotoFailed,
            expectedGeneration: cameraOpened
        )
        try await library.arrive("photo")
        await copying?.value
        model.open(bot: bot)
        XCTAssertEqual(try model.attachments.map(words), ["staged", "camera", "photo"])
        await GoatBotFullTestHarness.settle(model)
        model.cancelAllTasks()
    }

    func testARemovedComputerTakesItsFilesAlong() async throws {
        let files = GoatBotUnsentFiles()
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("b33-removed-\(UUID().uuidString).txt")
        try Data("x".utf8).write(to: file)
        let item = ComposerAttachmentItem(id: "a", fileName: "a.txt", mimeType: "text/plain", sizeLabel: "1 KB", localURI: file.absoluteString)
        let gone = GoatBotFullViewModel.chatKeyPrefix(machineID: "env") + "main\nthr", kept = GoatBotFullViewModel.chatKeyPrefix(machineID: "env2") + "main\nthr"
        files[gone].attachments = [item]
        files[kept].attachments = [photo("kept")]
        files.imports.start([library.pick("late")], home: gone) { _, _ in XCTFail("nobody wants it any more") }
        files.removeAll(machineID: "env")
        XCTAssertTrue(files[gone].attachments.isEmpty)
        XCTAssertEqual(files.imports.items, [])
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
        XCTAssertEqual(files[kept].attachments, [photo("kept")])
    }
}
