import AVFoundation
import SwiftUI
import XCTest
#if canImport(GoatClientCore)
import GoatClientCore
#endif
@testable import GoatMobileiOSCore

/// More ways the app could end itself. Every test here goes through code that was there before the fixes, where it ended the test
/// process or failed.
@MainActor
final class CrashSweepWave2Tests: XCTestCase {
    // MARK: - Observers off the main thread

    #if os(iOS)
    /// Reports a change of `key` from a background thread, as Core Animation can while a view goes away.
    private func changeOffTheMainThread(_ key: String, of scroll: UIScrollView) {
        let done = expectation(description: key)
        DispatchQueue.global().async {
            scroll.willChangeValue(forKey: key)
            scroll.didChangeValue(forKey: key)
            DispatchQueue.main.async { done.fulfill() }
        }
        wait(for: [done], timeout: 10)
    }

    func testTheThreadFeedIsToldOfAScrollOffTheMainThread() {
        let keeper = ThreadFeedOffsetKeeper(), scroll = UIScrollView(frame: CGRect(x: 0, y: 0, width: 390, height: 600))
        keeper.attach(scroll, places: ThreadFeedRowPlaces())
        for key in ["contentOffset", "contentInset"] { changeOffTheMainThread(key, of: scroll) }
        XCTAssertTrue(keeper.isAttached)
    }

    func testTheBotChatIsToldOfAScrollOffTheMainThread() async throws {
        let keeper = GoatBotFeedOffsetKeeper(), places = ThreadFeedRowPlaces()
        let screen = HostedScreen(ScrollView { Color.clear.frame(height: 2_000).modifier(GoatBotFeedLayoutProbe(keeper: keeper, places: places)) })
        defer { screen.close() }
        let isAttached = await screen.wait { keeper.isAttached }
        XCTAssertTrue(isAttached)
        let scroll = try XCTUnwrap(HostedScreen.views(in: screen.window).compactMap { $0 as? UIScrollView }.first)
        let observed = scroll
        await withCheckedContinuation { done in
            DispatchQueue.global().async {
                for key in ["contentOffset", "contentInset"] {
                    observed.willChangeValue(forKey: key)
                    observed.didChangeValue(forKey: key)
                }
                DispatchQueue.main.async { done.resume() }
            }
        }
        XCTAssertTrue(keeper.isAttached)
    }
    #endif

    // MARK: - Live voice

    /// What AVFoundation raises when a headset changes the sample rate between the question and the tap.
    func testAnExceptionOfTheAudioEngineIsAnError() async throws {
        let audio = AVFoundationLiveVoiceAudioManager(hardwareMode: .headlessEngine, startEngine: { _ in
            NSException(name: .init("com.apple.coreaudio.avfaudio"), reason: "required condition is false: format.sampleRate == hwFormat.sampleRate").raise()
        })
        do {
            try await audio.activateFullDuplex(speakerEnabled: true, onEvent: { _ in })
            XCTFail("the call has no engine")
        } catch {
            XCTAssertNotNil(error as? LiveVoiceV2Error, "\(error)")
        }
        let state = await audio.audioDiagnosticsSnapshot()
        XCTAssertFalse(state.isActivated)
        await audio.deactivateAndTeardown(reason: .sessionFailed)
    }

    // MARK: - A key sent twice

    func testTwoSpellingsOfOneHourAreAddedInTheChart() {
        func bucket(_ tokens: Int) -> UsageBucket {
            UsageBucket(key: "h", totalTokens: tokens, costUsd: 1, sessions: 1, byProvider: [UsageProviderAmount(provider: .codex, totalTokens: tokens, costUsd: 1)])
        }
        let columns = buildChartColumns(keys: ["h", "i"], buckets: [bucket(10), bucket(32)], metric: .tokens)
        XCTAssertEqual(columns.map(\.total), [42, 0])
        XCTAssertEqual(buildChartColumns(keys: ["h"], buckets: [bucket(10), bucket(32)], metric: .cost).map(\.total), [2])
    }

    func testAProviderNamedTwiceIsAddedOverComputers() throws {
        func computer(_ id: String) -> UsageEnvironmentRecord {
            let amounts = [3, 4].map { UsageProviderAmount(provider: .codex, totalTokens: $0, costUsd: 0.5) }
                + [UsageProviderAmount(provider: .claude, totalTokens: 1, costUsd: 0)]
            let bucket = UsageBucket(key: "2026-12-29", totalTokens: 8, costUsd: 1, sessions: 1, byProvider: amounts)
            return UsageEnvironmentRecord(id: id, label: id, enabled: true, connected: true, hasSummary: true, daily: [bucket], hourly: [bucket])
        }
        let merged = mergeUsage([computer("a"), computer("b"), computer("c")])
        for bucket in [try XCTUnwrap(merged.daily.first), try XCTUnwrap(merged.hourly.first)] {
            XCTAssertEqual(bucket.totalTokens, 24)
            XCTAssertEqual(bucket.byProvider.map(\.provider).count, 2)
            XCTAssertEqual(bucket.byProvider.first { $0.provider == .codex }?.totalTokens, 21)
            XCTAssertEqual(bucket.byProvider.first { $0.provider == .codex }?.costUsd, 3)
        }
    }

    func testAMachineIsListedOnceInTheSnapshotOfTheFleet() throws {
        let machines = ["Old", "New"].map { ["nodeId": "n1", "name": $0, "status": ["state": "online"]] as [String: Any] }
        let peers = try XCTUnwrap(LiveGoatCoreClientBotSettingsStore.parseFleetPeers(
            from: ["type": "fleet", "snapshot": ["machines": machines]], existing: []
        ))
        XCTAssertEqual(peers.map(\.name), ["New"])
    }

    func testANoteListedTwiceIsShownOnce() {
        let model = NotesRouteViewModel(hubs: [NotesHubOption(id: "hub", label: "Hub", isConnected: true, canEdit: true)], selectedHubID: "hub")
        let rows = ["Old", "New"].map { NotesListRow(path: "a.md", title: $0) }
        model.mergeOutboxRows(for: "hub", base: rows, client: PreviewGoatCoreClient(), outbox: GoatNotesOutboxStore(backend: nil))
        XCTAssertEqual(model.rows.map(\.title), ["New"])
    }

    private final class Accounts: SettingsProviderEnvironmentServing {
        func load(environmentID: String) async throws -> SettingsProviderEnvironment {
            SettingsProviderEnvironment(id: environmentID, label: environmentID, canManageProviders: true, canMutateProviderInstance: true,
                                        canRefreshProviders: true, canRemoveAuthMethod: true, supportsProviderInstancePreconditions: true,
                                        providerInstances: [:], providers: [])
        }
    }

    func testAComputerChosenTwiceHasOneSectionOfAccounts() async {
        let model = SettingsProviderAccountsPageModel(available: ["a", "b"], selected: ["a", "b", "a"], requested: "b", source: Accounts())
        await model.load()
        await model.load()
        XCTAssertEqual(model.environments.map(\.id), ["b", "a"])
    }

    func testAThreadListedTwiceIsOrdered() {
        let threads = (0..<2).map { _ in ThreadListFixtures.thread("same") }
        XCTAssertEqual(Set(WorkspaceViewModel.sortPriorityThreads(threads).map(\.id)), Set(threads.map(\.id)))
    }

    // MARK: - Text that changed

    func testAMentionIsPutIntoTheTextAsItIsNow() throws {
        let item = PullRequestFilterOptionItem(value: "mina", label: "mina")
        func apply(_ before: String, now: String) throws -> String {
            let token = try XCTUnwrap(PullRequestMentionDetector.detect(in: before, allowMentions: true, referenceSigils: ["#"]))
            return PullRequestMentionDetector.apply(item: item, to: now, token: token)
        }
        XCTAssertEqual(try apply("리뷰 부탁해요 @mi", now: ""), "", "the reply was sent")
        XCTAssertEqual(try apply("리뷰 부탁해요 @mi", now: "고마워"), "고마워")
        XCTAssertEqual(try apply("cc @m", now: "한글 @미"), "한글 @mina ")
        XCTAssertEqual(try apply("cc @m", now: "cc\n@min"), "cc\n@mina ")
        XCTAssertEqual(try apply("@m", now: "@m #12"), "@m #12")
        XCTAssertEqual(try apply("fixes #1", now: "fixes #12"), "fixes mina ")
    }

    func testASelectionWithoutAnEndStopsAtTheEndOfTheText() {
        let text = "가나다", whole = NoteMarkdownFormatter.safeUTF16Range(NSRange(location: 1, length: NSNotFound), in: text)
        XCTAssertEqual(text[whole], "나다")
        XCTAssertTrue(NoteMarkdownFormatter.safeUTF16Range(NSRange(location: NSNotFound, length: NSNotFound), in: text).isEmpty)
    }

    #if !canImport(GoatClientCore) || !os(iOS)
    func testAColonIsNoColumnOfATable() {
        XCTAssertFalse(MarkdownBlockParser.parse("| a |\n| : |\n| b |").isEmpty)
    }

    func testAFolderNamedDocumentsIsNoContainer() {
        XCTAssertThrowsError(try ComposerDraftStore.rebaseAttachmentPathOrThrow(
            "/containers/data/application/documents/t3-composer-attachments/a.png",
            currentDocumentsURI: "/containers/Data/Application/00000000-0000-0000-0000-000000000001/Documents"
        ))
    }
    #endif

    // MARK: - Numbers at their limits

    func testTheOldestTimeStillHasAPlace() {
        let oldest = ThreadSummary(
            id: "oldest", title: "Oldest", projectName: "goat", machineName: "Mac", previewText: "", runState: .idle, unreadCount: 0,
            isPinned: false, updatedAt: Date(timeIntervalSince1970: -9_223_372_036_854_775.808)
        )
        let row = ThreadListRowModel(
            thread: oldest, lifecycle: ThreadListLifecycle(), variant: .card, snoozed: false, pinned: false, canMoveUp: false, canMoveDown: false
        )
        let job = ExternalJobItem(environmentID: "m", job: FfiExternalJob(
            jobId: "j", title: "Job", clientLabel: "A", clientKind: "other", repo: nil, branch: nil, updatedAt: "2026-12-24T08:00:00Z",
            status: .done, counts: FfiGroupCounts(total: 1, running: 0, needsYou: 0, unread: 0), failed: 0, unavailable: 0
        ))
        let shown = ThreadsListDisplayItems.build(items: [.priorityHeader(count: 1), .row(row)], pending: [], jobs: [job])
        XCTAssertEqual(shown.filter { if case .externalJob = $0 { true } else { false } }.count, 1)
        XCTAssertEqual(shown.filter { if case .row = $0 { true } else { false } }.count, 1)
    }

    func testOutputPastTheLargestOffsetIsIgnored() {
        var buffer = LiveToolOutputBuffer()
        XCTAssertTrue(buffer.apply(offset: 0, text: "one", replace: false))
        XCTAssertFalse(buffer.apply(offset: .max, text: "two", replace: false))
        XCTAssertFalse(buffer.apply(offset: .max - 1, text: "two", replace: true))
        XCTAssertEqual(buffer.text, "one")
        XCTAssertTrue(buffer.apply(offset: 3, text: "!", replace: false))
        XCTAssertEqual(buffer.text, "one!")
    }

    func testAScreenOfALivePreviewCanClaimAnySize() async throws {
        let broker = LivePreviewRelayBroker()
        let (events, continuation) = AsyncStream<RemoteBrowserFrameEvent>.makeStream()
        broker.registerFrameSubscriber(subID: "s", environmentID: "e", continuation: continuation)
        let large = 1 << 40
        broker.handleFrame("preview_frame", root: ["subId": "s", "event": [
            "type": "frame", "seq": 1, "width": large, "height": large, "viewportWidth": large, "viewportHeight": large, "data": "AA==",
        ] as [String: Any]], environmentID: "e")
        continuation.finish()
        var widths: [Int] = []
        for await case .frame(let frame) in events { widths.append(frame.width) }
        XCTAssertEqual(widths, [large])
        // A tap on its far edge.
        let corner = RemoteBrowserCoordinateMapper.viewportPoint(RemoteBrowserNormalizedPoint(x: 1, y: 1), viewportWidth: Double(Int.max), viewportHeight: 1e300)
        XCTAssertEqual([corner?.x, corner?.y], [.max, .max])
    }

    func testTextOfNumbersWithoutAnEnd() {
        XCTAssertFalse(UsageFormatting.formatCount(Double.infinity).isEmpty)
        XCTAssertEqual(UsageFormatting.formatCount(Double.nan), "0")
        XCTAssertFalse(UsageFormatting.formatDuration(.infinity).isEmpty)
        XCTAssertFalse(UsageFormatting.formatDuration(1e300).isEmpty)
        XCTAssertFalse(ThreadWorkLogText.formatDuration(milliseconds: 1e300).isEmpty)
        let model = SettingsMemoryV2Semantic(
            enabled: true, state: .downloading, modelLabel: "m", downloadPercent: .infinity, indexedSections: 0, ramBytes: 0, error: nil
        )
        XCTAssertFalse(SettingsMemoryV2Helpers.formatSemanticStateLabel(model).isEmpty)
    }

    func testALayoutWithoutANumberIsMeasured() {
        let feed = ThreadFeedCoarseScrollState.from(.measure(offsetY: 0, containerHeight: .nan, contentHeight: .infinity, insetTop: 0, insetBottom: 0))
        XCTAssertEqual(feed.roundedContentHeight, .max)
        XCTAssertEqual(feed.roundedViewportHeight, 0)
        let bot = GoatBotFeedScrollGeometry.measure(offsetY: 0, containerHeight: 1e300, contentHeight: 1e300, insetBottom: 0)
        XCTAssertEqual(bot.roundedContentHeight, .max)
        XCTAssertNotNil(MediaMaskCanvasModel.renderMaskPNG(strokes: [], pixelSize: CGSize(width: CGFloat.nan, height: 1)))
    }

    func testAPictureOfAnySizeHasACost() throws {
        let image = try XCTUnwrap(Self.onePixel())
        XCTAssertEqual(GoatCachedImage(platformImage: image, pixelSize: CGSize(width: 1e300, height: 1e300)).costBytes, .max)
    }

    private static func onePixel() -> GoatPlatformImage? {
        let context = CGContext(data: nil, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4, space: CGColorSpaceCreateDeviceRGB(),
                                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        #if canImport(UIKit)
        return context?.makeImage().map { UIImage(cgImage: $0) }
        #else
        return context?.makeImage().map { NSImage(cgImage: $0, size: .zero) }
        #endif
    }

    func testAQuotaPastEveryDateHasNoPace() {
        let window = UsageLimitWindow(id: "w", label: "W", usedPercent: 1, resetsAt: Date(timeIntervalSince1970: 1e300), windowDurationMins: 1e300)
        _ = window.evenPaceRemaining(now: Date(timeIntervalSince1970: 0))
        XCTAssertEqual(LiveGoatCoreClient.parseWireTimestampMs(["ms": UInt64(1)], msKey: "ms", rfcKey: "at"), 1)
    }

    func testAClockSetBackDoesNotPutOffAPicture() {
        var governor = BotAvatarRetryGovernor()
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        governor.markLoadFailed(for: "bot", at: now)
        guard case .scheduleAfter(let seconds) = governor.evaluateNotification(for: "bot", now: now.addingTimeInterval(-86_400)) else {
            return XCTFail("the picture is asked for again later")
        }
        XCTAssertLessThanOrEqual(seconds, BotAvatarRetryGovernor.baseCooldownSeconds)
    }

    // MARK: - Answers that come twice

    func testAShareSheetThatAnswersTwiceIsHeardOnce() async {
        let result = await ThreadMediaSharePresenter.shareResult(URL(fileURLWithPath: "/unused"), present: { _, completion in
            completion(true)
            completion(false)
        })
        XCTAssertTrue(result)
    }

    // MARK: - Another queue on the main thread

    /// The main thread runs the work of another queue while it waits for it. That is not the main queue.
    func testASettingChangedOnAnotherQueueIsFollowedOnTheMainOne() async throws {
        let suite = "CrashSweepWave2Tests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let reading = GoatReadingPreferences(defaults: defaults)
        let storage = UserDefaultsPreferenceStorage(defaults: defaults)
        let before = reading.rendersMath
        nonisolated(unsafe) let shared = storage
        DispatchQueue(label: "other").sync {
            XCTAssertTrue(Thread.isMainThread)
            shared.saveData(Data(#"{"mathRenderingEnabled":\#(!before)}"#.utf8))
            XCTAssertEqual(reading.rendersMath, before, "nothing of the main actor runs here")
        }
        await withCheckedContinuation { turn in DispatchQueue.main.async { turn.resume() } }
        XCTAssertEqual(reading.rendersMath, !before)
    }

    // MARK: - Kept that way

    private func source(_ path: String) throws -> String {
        try String(contentsOf: Self.root.appendingPathComponent(path), encoding: .utf8)
    }

    private nonisolated static let root = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    /// `Dictionary(uniqueKeysWithValues:)` ends the app on a key that comes twice. These files take their keys from a set, from another
    /// dictionary, from a list in the code or from the preview.
    func testKeysFromAComputerMayComeTwice() throws {
        let allowed: Set<String> = [
            "TerminalErgonomicsStandIn.swift", "GoatAppDelegate.swift", "LiveGoatCoreClient+Memory.swift", "NotesOutboxWorker.swift",
            "ComposerPickerL10n.swift", "PreviewThreadListActions.swift", "TerminalParity.swift", "GoatDeepLink.swift",
            "PreviewGoatCoreClient.swift", "PreviewGoatCoreClient+DiffAndFiles.swift",
        ]
        let files = try XCTUnwrap(FileManager.default.enumerator(at: Self.root.appendingPathComponent("Sources"), includingPropertiesForKeys: nil))
        var found: Set<String> = []
        for case let file as URL in files where file.pathExtension == "swift" {
            if try String(contentsOf: file, encoding: .utf8).contains("uniqueKeysWithValues:") { found.insert(file.lastPathComponent) }
        }
        XCTAssertEqual(found.subtracting(allowed), [])
    }

    /// The share extension is not part of the test bundle.
    func testTheShareExtensionSendsOnceAndNeverHoldsAFile() throws {
        let code = try source("Extensions/Share/GoatShareViewController.swift")
        XCTAssertTrue(code.contains("guard let self, !isSending else { return }"))
        XCTAssertTrue(code.contains("guard presentedViewController == nil, view.window != nil else { return false }"))
        XCTAssertFalse(code.contains("loadDataRepresentation"))
        XCTAssertTrue(try source("project.yml").contains("- path: Sources/Core/ShareStaging"))
    }

    /// iOS calls the handler on a queue of its own.
    func testTheBackgroundTaskEndsOffTheMainActor() throws {
        XCTAssertTrue(try source("Sources/App/GoatAppDelegate+BackgroundSync.swift").contains("task.expirationHandler = { @Sendable "))
    }
}
