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

    func testAThreadMessageWaitsForAPhotoFromICloud() async throws {
        let model = await thread()
        let copying = model.importPickedFiles([library.pick("photo")])
        // Nothing has run yet: this is the state in which the picker closes.
        XCTAssertFalse(model.canSendDraft)
        XCTAssertEqual(model.pendingAttachmentImports.count, 1, "a placeholder stands for the photo")
        let sentEarly = await model.sendDraft()
        XCTAssertFalse(sentEarly)
        await model.queueCurrentDraftToOutbox()
        XCTAssertEqual(model.draftText, "Look at this", "the words did not leave alone")

        try await library.arrive("photo")
        await copying?.value
        XCTAssertEqual(try model.stagedAttachments.map(words), ["photo"])
        XCTAssertEqual(model.pendingAttachmentImports, [])
        XCTAssertTrue(model.canSendDraft)
        XCTAssertFalse(library.given.contains { FileManager.default.fileExists(atPath: $0.path) }, "the temporary copy is gone")
        let sent = await model.sendDraft()
        XCTAssertTrue(sent)
    }

    func testAPhotoAloneShowsSendAndNotAnEmptyComposer() async throws {
        let model = await thread()
        model.draftText = ""
        let copying = model.importPickedFiles([library.pick("photo")])
        XCTAssertFalse(model.trailingControlInput.draftIsEmpty)
        XCTAssertFalse(model.canSendDraft)
        try await library.arrive("photo")
        await copying?.value
        XCTAssertTrue(model.canSendDraft)
    }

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

    func testAPhotoThatNeverArrivesCanBeRemoved() async throws {
        let model = await thread()
        let copying = model.importPickedFiles([library.pick("stuck"), library.pick("next")])
        await library.untilAsked(for: "stuck")
        model.attachmentImports.cancel(try XCTUnwrap(model.pendingAttachmentImports.first).id)
        XCTAssertEqual(model.pendingAttachmentImports.count, 1)
        // It arrives after all, and nobody wants it any more.
        try await library.arrive("stuck")
        try await library.arrive("next")
        await copying?.value
        XCTAssertEqual(try model.stagedAttachments.map(words), ["next"])
        XCTAssertFalse(library.given.contains { FileManager.default.fileExists(atPath: $0.path) })
        XCTAssertTrue(model.canSendDraft)
    }

    /// Review round 1, P2-3: a queued message keeps its own files, so its Save does not wait for the draft's photo.
    func testAPhotoOfTheDraftDoesNotBlockAQueuedEdit() async throws {
        let model = await thread()
        let copying = model.importPickedFiles([library.pick("photo")])
        model.beginEditingHostQueuedInput(ThreadQueuedInputSummary(inputID: "in_1", text: "Queued"))
        XCTAssertEqual(model.pendingAttachmentImports, [])
        XCTAssertTrue(model.canSendDraft, "Save of the queued message")
        model.cancelEditingQueuedMessage()
        XCTAssertEqual(model.pendingAttachmentImports.count, 1)
        XCTAssertFalse(model.canSendDraft, "the draft waits again")
        try await library.arrive("photo")
        await copying?.value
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

    func testPicksKeepTheirOrder() async throws {
        let model = await thread()
        model.importPickedFiles([library.pick("a"), library.pick("b")])
        let last = model.importPickedFiles([library.pick("c")])
        XCTAssertEqual(model.attachmentSlotsInUse, 3)
        for name in ["a", "b", "c"] { try await library.arrive(name) }
        await last?.value
        XCTAssertEqual(try model.stagedAttachments.map(words), ["a", "b", "c"])
    }

    // MARK: The copy itself

    func testACopyFromTheLibraryIsReadAndDoesNotLookOld() async throws {
        let source = FileManager.default.temporaryDirectory.appendingPathComponent("b33-source-\(UUID().uuidString).mov")
        try Data("clip".utf8).write(to: source)
        try FileManager.default.setAttributes([.modificationDate: Date(timeIntervalSince1970: 0)], ofItemAtPath: source.path)
        defer { try? FileManager.default.removeItem(at: source) }
        let provider = NSItemProvider()
        provider.registerFileRepresentation(forTypeIdentifier: UTType.quickTimeMovie.identifier, fileOptions: [], visibility: .all) { give in
            give(source, false, nil)
            return nil
        }
        XCTAssertTrue(ComposerAttachmentPickers.pickedFile(provider).isVideo)
        let answer = try await ComposerAttachmentPickers.copyPickerItemToTemp(provider)
        let copy = try XCTUnwrap(answer)
        defer { try? FileManager.default.removeItem(at: copy) }
        XCTAssertEqual(try Data(contentsOf: copy), Data("clip".utf8))
        let date = try XCTUnwrap(copy.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate)
        XCTAssertGreaterThan(date, Date(timeIntervalSinceNow: -250), "the sweep of old copies would delete it")
    }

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

    /// Both pickers hand their photos over first and close after that.
    func testBothPickersStartTheImportBeforeTheyClose() throws {
        let features = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features", isDirectory: true)
        for (file, closing) in [
            ("Threads/Detail/ComposerAttachmentMenu.swift", "isPhotoPickerPresented = false"),
            ("Bots/Chat/GoatBotComposerViews.swift", "showsPhotos = false"),
        ] {
            let source = try String(contentsOf: features.appendingPathComponent(file), encoding: .utf8)
            let picker = try XCTUnwrap(source.range(of: ") { results in")).upperBound
            let start = try XCTUnwrap(source.range(of: "importPicked(results)", range: picker..<source.endIndex), file)
            let close = try XCTUnwrap(source.range(of: closing, range: picker..<source.endIndex), file)
            XCTAssertLessThan(start.lowerBound, close.lowerBound, file)
        }
    }

    // MARK: Bot Chat

    func testABotMessageWaitsForAPhotoFromICloud() async throws {
        let service = ScriptedGoatBotService(), model = await GoatBotFullTestHarness.loaded(service)
        model.composerText = "Look at this"
        XCTAssertTrue(model.canSubmit)
        let copying = model.importPickedFiles([library.pick("photo")])
        XCTAssertFalse(model.canSubmit)
        XCTAssertEqual(model.pendingAttachmentImports.count, 1)
        model.sendWithComposerTriggers()
        XCTAssertEqual(model.composerText, "Look at this", "the words did not leave alone")

        try await library.arrive("photo")
        await copying?.value
        XCTAssertEqual(try model.attachments.map(words), ["photo"])
        XCTAssertTrue(model.canSubmit)
        model.sendWithComposerTriggers()
        await service.arrived("send")
        let sent = await service.sent
        XCTAssertEqual(sent.map(\.attachments), [1], "one message, with its photo")
    }

    func testAFailedBotPhotoIsNamedAndFreesSend() async throws {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        model.composerText = "Look at this"
        let copying = model.importPickedFiles([library.pick("lost")])
        await library.fail("lost", NotDownloaded())
        await copying?.value
        XCTAssertEqual(model.attachmentAlert?.message, "The photo could not be downloaded.")
        XCTAssertTrue(model.canSubmit)
    }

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

    /// A camera photo is larger than a message takes, so it is made smaller first. It exists nowhere else.
    func testAPhotoBeingMadeSmallerStaysWithItsChat() async throws {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        // Too large and no picture, so its own chat has to hear about it.
        let large = Data(count: GoatBotAttachmentLimits.maxImageBytes + 1)
        model.stageData(large, fileName: "camera.jpg", mimeType: "image/jpeg", failureTitle: GoatBotChatCopy.takePhotoFailed)
        XCTAssertEqual(model.attachmentsBeingFitted, 1)
        model.selectChat("chat-release")
        XCTAssertEqual(model.attachmentsBeingFitted, 0)
        let main = try XCTUnwrap(model.attachmentHome(of: model.generation - 1)).chat
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        // discipline-allow: test-fixed-sleep looks again until the photo is settled, with a deadline
        while model.unsentFiles[main].beingFitted > 0, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(5)) }
        XCTAssertNil(model.attachmentAlert, "nothing about it in the other chat")
        model.selectChat("chat-main")
        XCTAssertEqual(model.attachmentsBeingFitted, 0)
        XCTAssertEqual(model.attachmentAlert?.title, GoatBotChatCopy.takePhotoFailed)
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

    /// Going back to the list of bots closes the screen, and the bot opens with a new model.
    private func screen(_ files: GoatBotUnsentFiles) async -> GoatBotFullViewModel {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        model.unsentFiles = files
        return model
    }

    func testFilesOutliveTheScreen() async throws {
        let files = GoatBotUnsentFiles()
        var first: GoatBotFullViewModel? = await screen(files)
        first?.stageData(Data("x".utf8), fileName: "a.txt", mimeType: "text/plain", failureTitle: GoatBotChatCopy.attachFailed)
        let staged = try XCTUnwrap(first?.attachments.first)
        first?.cancelAllTasks()
        first = nil

        let second = await screen(files)
        XCTAssertEqual(second.attachments, [staged])
        XCTAssertEqual(try words(of: staged), "x")
        XCTAssertTrue(second.canSubmit)
        second.selectChat("chat-release")
        XCTAssertEqual(second.attachments, [])
        await GoatBotFullTestHarness.settle(second)
    }

    /// Review round 1: the reopened chat did not know about the photo, so its words went alone.
    func testAReopenedChatStillWaitsForItsPhoto() async throws {
        let files = GoatBotUnsentFiles()
        var first: GoatBotFullViewModel? = await screen(files)
        let copying = first?.importPickedFiles([library.pick("photo"), library.pick("lost")])
        first?.cancelAllTasks()
        first = nil

        let second = await screen(files)
        second.composerText = "Look at this"
        XCTAssertEqual(second.pendingAttachmentImports.count, 2)
        XCTAssertFalse(second.canSubmit)
        second.sendWithComposerTriggers()
        XCTAssertEqual(second.composerText, "Look at this")
        try await library.arrive("photo")
        await library.fail("lost", NotDownloaded())
        await copying?.value
        XCTAssertEqual(try second.attachments.map(words), ["photo"])
        XCTAssertEqual(second.attachmentAlert?.message, "The photo could not be downloaded.")
        XCTAssertTrue(second.canSubmit)
    }

    /// Review round 1, P2-2: the failure waits for its own chat.
    func testAPhotoThatFailsInAnotherChatIsNamedThere() async throws {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        let copying = model.importPickedFiles([library.pick("lost")])
        model.selectChat("chat-release")
        await library.fail("lost", NotDownloaded())
        await copying?.value
        XCTAssertNil(model.attachmentAlert)
        model.selectChat("chat-main")
        XCTAssertEqual(model.attachmentAlert?.message, "The photo could not be downloaded.")
        model.dismissAttachmentAlert()
        XCTAssertNil(model.attachmentAlert)
        await GoatBotFullTestHarness.settle(model)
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

    /// Review round 2: Bot Chat had the same wait for a photo that a queued message does not take.
    func testAPhotoOfTheDraftDoesNotBlockAQueuedBotEdit() async throws {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        let copying = model.importPickedFiles([library.pick("photo")])
        model.queuedEdit = GoatBotQueuedEdit(rowID: "q1", fileCount: 0, original: "Queued")
        model.composerText = "Queued, changed"
        XCTAssertTrue(model.canSubmit)
        model.composerText = " "
        XCTAssertFalse(model.canSubmit, "a queued message needs words")
        model.cancelQueuedEdit()
        model.composerText = "Look at this"
        XCTAssertFalse(model.canSubmit, "the draft waits")
        try await library.arrive("photo")
        await copying?.value
        XCTAssertTrue(model.canSubmit)
    }

    /// What the app builds for the route, not a model with a store of the test.
    func testEveryBotScreenOfTheAppUsesTheSameFiles() {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient())
        let models = (0..<2).map { _ in
            GoatBotRouteScreen.makeViewModel(route: .goatBot(botId: nil, rosterEnvironmentId: nil), workspace: workspace, state: GoatBotRouteState())
        }
        XCTAssertTrue(models.allSatisfy { $0.unsentFiles === GoatBotUnsentFiles.shared })
    }

    func testASlowPhotoInOneChatDoesNotHoldUpAnother() async throws {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        let slow = model.importPickedFiles([library.pick("slow")])
        model.selectChat("chat-release")
        let quick = model.importPickedFiles([library.pick("quick")])
        try await library.arrive("quick")
        await quick?.value
        XCTAssertEqual(try model.attachments.map(words), ["quick"])
        try await library.arrive("slow")
        await slow?.value
        await GoatBotFullTestHarness.settle(model)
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
