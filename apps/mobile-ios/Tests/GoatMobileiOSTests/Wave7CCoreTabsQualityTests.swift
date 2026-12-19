import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class Wave7CCoreTabsQualityTests: XCTestCase {
    private static var sourcesRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // mobile-ios
            .appendingPathComponent("Sources")
    }

    private func readSource(_ relativePath: String, file: StaticString = #filePath, line: UInt = #line) throws -> String {
        let url = Self.sourcesRoot.appendingPathComponent(relativePath)
        guard FileManager.default.fileExists(atPath: url.path) else {
            XCTFail("Missing source file at \(url.path)", file: file, line: line)
            return ""
        }
        return try String(contentsOf: url, encoding: .utf8)
    }

    // MARK: - P0-1: Real machineID resolution (never display name)

    @MainActor
    func testP0_1_OpenBotThreadWithDisplayNameDifferentFromMachineIDSurvivesRefresh() async {
        let machine = MachineSummary(
            id: "env-mac-studio-01",
            name: "Mac Studio",
            transportLabel: "Direct LAN",
            status: .online,
            activeThreadCount: 2,
            routeKind: .directLAN,
            hostAddress: "192.168.1.42:47021",
            latencyMillis: 4
        )
        let bot = BotRosterItem(
            id: "bot-main",
            name: "GOAT",
            roleSummary: "Primary coordinator",
            machineName: "Mac Studio",
            activityState: .working,
            needsYou: false,
            unreadCount: 1,
            activeThreadID: "thr-bot-1"
        )
        let thread = ThreadSummary(
            id: "thr-bot-1",
            title: "Bot task",
            projectName: "goat",
            machineName: "Mac Studio",
            previewText: "Running checks",
            updatedRelativeLabel: "1m",
            runState: .running,
            unreadCount: 1,
            isPinned: false,
            machineID: "env-mac-studio-01"
        )
        let snapshot = WorkspaceSnapshot(
            accountInitials: "J",
            activeMachine: machine,
            machines: [machine],
            bots: [bot],
            threads: [thread],
            inboxItems: [],
            librarySections: []
        )
        let client = PreviewGoatCoreClient(snapshot: snapshot, page2Threads: [], messagesByThreadID: [:])
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()

        XCTAssertEqual(workspace.resolvedMachineID(for: bot, threadID: "thr-bot-1"), "env-mac-studio-01")
        XCTAssertEqual(workspace.resolvedMachineID(for: bot, threadID: nil), "env-mac-studio-01")

        // Even if a caller passes the display name, openThread resolves canonical machineID
        // so subsequent workspace.refresh() never evicts the open thread.
        workspace.openThread(id: "thr-bot-1", machineID: bot.machineName)
        XCTAssertEqual(workspace.selectedThreadMachineID, "env-mac-studio-01")
        await workspace.refresh()
        XCTAssertEqual(workspace.selectedThreadID, "thr-bot-1")
        XCTAssertEqual(workspace.selectedThreadMachineID, "env-mac-studio-01")
    }

    func testP0_1_BotsTabViewNeverPassesDisplayNameAsMachineIDAndPassesCreatedMachineID() throws {
        let botsTabSource = try readSource("Features/Bots/BotsTabView.swift")
        XCTAssertFalse(
            botsTabSource.contains("machineID: bot.machineName"),
            "BotsTabView must never pass display name bot.machineName as machineID"
        )
        XCTAssertTrue(
            botsTabSource.contains("openLaunchedThreadIfContextUnchanged")
                || botsTabSource.contains("machineID: created.machineID"),
            "BotsTabView must preserve created.machineID when opening a newly launched bot thread"
        )
    }

    // MARK: - P0-2: Retain PairingViewModel across shell re-renders

    @MainActor
    func testP0_2_PairingViewModelSurvivesRefreshAndResetsOnDismiss() async {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()

        XCTAssertNil(workspace.activePairingViewModel)
        XCTAssertFalse(workspace.isPairingSheetPresented)

        workspace.presentPairing()
        guard let firstVM = workspace.activePairingViewModel else {
            return XCTFail("Expected activePairingViewModel after presentPairing()")
        }
        XCTAssertTrue(workspace.isPairingSheetPresented)

        firstVM.selectedInputTab = .manualCode
        firstVM.manualCodeText = "ABCD1234"
        firstVM.qrPayloadText = "goat2-native://pair?host=100.84.12.9:47021"

        // Parent refresh / re-render must NOT replace the active PairingViewModel or clear typed inputs.
        await workspace.refresh()
        workspace.presentPairing()
        XCTAssertTrue(workspace.activePairingViewModel === firstVM)
        XCTAssertEqual(workspace.activePairingViewModel?.manualCodeText, "ABCD1234")
        XCTAssertEqual(workspace.activePairingViewModel?.qrPayloadText, "goat2-native://pair?host=100.84.12.9:47021")

        // Dismiss clears it; next presentation allocates a fresh PairingViewModel.
        workspace.dismissPairing()
        XCTAssertNil(workspace.activePairingViewModel)
        XCTAssertFalse(workspace.isPairingSheetPresented)

        workspace.presentPairing()
        XCTAssertNotNil(workspace.activePairingViewModel)
        XCTAssertFalse(workspace.activePairingViewModel === firstVM)
        XCTAssertEqual(workspace.activePairingViewModel?.manualCodeText, "")
    }

    func testP0_2_WorkspaceShellDoesNotRecreatePairingViewModelInlineInSheet() throws {
        let shellSource = try readSource("Features/Workspace/WorkspaceShellView.swift")
        XCTAssertFalse(
            shellSource.contains("PairingViewModel("),
            "WorkspaceShellView must not construct PairingViewModel inline inside .sheet"
        )
    }

    // MARK: - P0-3: Native List for working swipeActions on Threads

    func testP0_3_ThreadsTabUsesListSoSwipeActionsActivate() throws {
        let threadsTabSource = try readSource("Features/Threads/ThreadsTabView.swift")
        XCTAssertTrue(
            threadsTabSource.contains("List {") || threadsTabSource.contains("List("),
            "ThreadsTabView must render rows in a plain List so .swipeActions work"
        )
        XCTAssertTrue(
            threadsTabSource.contains(".listStyle(.plain)"),
            "ThreadsTabView List must use .listStyle(.plain)"
        )
    }

    // MARK: - P0-4: Honest header primary action buttons

    @MainActor
    func testP0_4_ThreadsAndBotsPrimaryHeaderActionsComposeOrQuickLaunchAndFallbackOnlyWhenEmpty() async {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        let threadsVM = ThreadsViewModel()
        let botsVM = BotsViewModel()

        // Before snapshot loads (no hosts/bots) -> fallback to pairing.
        XCTAssertEqual(threadsVM.resolvePrimaryHeaderAction(snapshot: nil), .pairMachine)
        XCTAssertEqual(botsVM.resolvePrimaryHeaderAction(snapshot: nil), .pairMachine)

        // Loaded snapshot with active machine & bots -> Threads composes, Bots quick-launches primary bot.
        await workspace.refresh()
        guard let snapshot = workspace.snapshot else {
            return XCTFail("Expected loaded snapshot")
        }

        switch botsVM.resolvePrimaryHeaderAction(snapshot: snapshot) {
        case .quickLaunch(let bot):
            XCTAssertEqual(bot.id, "bot-main")
        case .pairMachine:
            XCTFail("Expected Bots header + to quick-launch primary bot when host and bots exist")
        }

        switch threadsVM.resolvePrimaryHeaderAction(snapshot: snapshot) {
        case .composeNewThread(let defaultBot, let availableBots):
            XCTAssertEqual(defaultBot.id, "bot-main")
            XCTAssertEqual(availableBots.count, snapshot.bots.count)
            threadsVM.beginNewThreadCompose(defaultBot: defaultBot)
            XCTAssertTrue(threadsVM.isNewThreadSheetPresented)

            threadsVM.composePromptText = "   "
            let emptyAttempt = await threadsVM.submitNewThread(using: client)
            XCTAssertNil(emptyAttempt)
            if case .failed(let msg) = threadsVM.composeState {
                XCTAssertTrue(msg.contains("prompt"))
            } else {
                XCTFail("Expected validation failure on empty prompt")
            }

            threadsVM.composePromptText = "Audit iOS core tabs"
            let created = await threadsVM.submitNewThread(using: client)
            XCTAssertNotNil(created)
            XCTAssertFalse(threadsVM.isNewThreadSheetPresented)
        case .pairMachine:
            XCTFail("Expected Threads header compose to open new thread composer when host and bots exist")
        }

        // Snapshot with no active machine or no bots -> fallback to pairing.
        let emptyBotsSnapshot = WorkspaceSnapshot(
            accountInitials: "J",
            activeMachine: snapshot.activeMachine,
            machines: snapshot.machines,
            bots: [],
            threads: [],
            inboxItems: [],
            librarySections: []
        )
        XCTAssertEqual(threadsVM.resolvePrimaryHeaderAction(snapshot: emptyBotsSnapshot), .pairMachine)
        XCTAssertEqual(botsVM.resolvePrimaryHeaderAction(snapshot: emptyBotsSnapshot), .pairMachine)
    }

    func testP0_4_HeaderTrailingActionsDoNotUnconditionallyOpenPairing() throws {
        let threadsTabSource = try readSource("Features/Threads/ThreadsTabView.swift")
        XCTAssertFalse(
            threadsTabSource.contains("onTrailingTap: { workspace.presentPairing() }"),
            "ThreadsTabView square.and.pencil must not unconditionally open Pairing"
        )
        let botsTabSource = try readSource("Features/Bots/BotsTabView.swift")
        XCTAssertFalse(
            botsTabSource.contains("onTrailingTap: { workspace.presentPairing() }"),
            "BotsTabView plus button must not unconditionally open Pairing"
        )
    }

    // MARK: - P0-6: Preserve loaded snapshot on single-action errors

    @MainActor
    func testP0_6_SelectMachineAndResolveDecisionFailuresPreserveLoadedSnapshot() async {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()
        XCTAssertNotNil(workspace.snapshot)
        let loadedBefore = workspace.snapshot

        // 1. selectMachine failure while loaded must preserve snapshot and show connectionBannerMessage
        client.forcedError = .rpcFailure(message: "Temporary host switch failure")
        await workspace.selectMachine(id: "macbookpro2")
        XCTAssertEqual(workspace.snapshot, loadedBefore, "selectMachine error must not wipe loaded workspace")
        XCTAssertEqual(workspace.connectionBannerMessage, "Temporary host switch failure")

        workspace.dismissConnectionBanner()
        XCTAssertNil(workspace.connectionBannerMessage)

        // 2. resolveDecision failure while loaded must preserve snapshot and show connectionBannerMessage
        client.forcedError = .rpcFailure(message: "Temporary decision RPC failure")
        await workspace.resolveDecision(id: "dec-ask-2", action: .approve)
        XCTAssertEqual(workspace.snapshot, loadedBefore, "resolveDecision error must not wipe loaded workspace")
        XCTAssertEqual(workspace.connectionBannerMessage, "Temporary decision RPC failure")
    }

    // MARK: - P0-7: No dead no-op chevron rows in Library

    @MainActor
    func testP0_7_LibraryDestinationResolutionAndArchiveNavigation() {
        XCTAssertEqual(LibrarySectionDestination.resolve(sectionID: "pull-requests"), .pullRequests)
        XCTAssertEqual(LibrarySectionDestination.resolve(sectionID: "archive"), .archivedThreads)
        XCTAssertEqual(LibrarySectionDestination.resolve(sectionID: "files"), .files)
        XCTAssertEqual(LibrarySectionDestination.resolve(sectionID: "diff"), .diff)
        XCTAssertEqual(LibrarySectionDestination.resolve(sectionID: "terminal"), .terminal)
        XCTAssertNil(LibrarySectionDestination.resolve(sectionID: "notes"))
        XCTAssertNil(LibrarySectionDestination.resolve(sectionID: "artifacts"))

        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        workspace.selectedTab = .library
        workspace.openArchivedThreads()
        XCTAssertEqual(workspace.selectedTab, .threads)
        XCTAssertEqual(workspace.pendingThreadsFilterScope, .archived)
    }

    func testP0_7_LibraryTabDoesNotRenderDeadChevronRowsForUnhandledSections() throws {
        let libraryTabSource = try readSource("Features/Library/LibraryTabView.swift")
        XCTAssertFalse(
            libraryTabSource.contains("if section.id == \"pull-requests\""),
            "LibraryTabView must route through explicit destination resolution and omit chevrons for unhandled sections"
        )
        XCTAssertTrue(libraryTabSource.contains("LibrarySectionDestination.resolve"))
        XCTAssertTrue(libraryTabSource.contains("if showsDisclosure"))
    }

    // MARK: - P1-1..P1-5: Design philosophy & presentation model contracts

    func testP1_1_And_P1_2_PurePresentationModelsEnforceMonochromeAndSilentDefaults() {
        // Threads: idle is silent, running & failed are neutral ink, only needsApproval is attention.
        XCTAssertNil(ThreadRowStatusPresentation.presentation(for: .idle))
        XCTAssertEqual(ThreadRowStatusPresentation.presentation(for: .running)?.tone, .neutral)
        XCTAssertEqual(ThreadRowStatusPresentation.presentation(for: .failed)?.tone, .neutral)
        XCTAssertEqual(ThreadRowStatusPresentation.presentation(for: .needsApproval)?.tone, .attention)

        // Bots: idle is silent, working is neutral, needsAttention is attention, offline is danger; OK/Success hidden.
        XCTAssertNil(BotActivityPresentation.presentation(for: .idle))
        XCTAssertEqual(BotActivityPresentation.presentation(for: .working)?.tone, .neutral)
        XCTAssertEqual(BotActivityPresentation.presentation(for: .needsAttention)?.tone, .attention)
        XCTAssertEqual(BotActivityPresentation.presentation(for: .offline)?.tone, .danger)
        XCTAssertFalse(BotActivityPresentation.shouldDisplayScheduleOutcome("OK"))
        XCTAssertFalse(BotActivityPresentation.shouldDisplayScheduleOutcome("Success"))
        XCTAssertFalse(BotActivityPresentation.shouldDisplayScheduleOutcome("   "))
        XCTAssertTrue(BotActivityPresentation.shouldDisplayScheduleOutcome("Paused by operator"))

        // Inbox bucket headers: only needsYou uses attention; running is neutral; unreadDone & snoozed omit dots.
        XCTAssertEqual(InboxBucketHeaderPresentation.presentation(for: .needsYou), InboxBucketHeaderPresentation(showsDot: true, tone: .attention))
        XCTAssertEqual(InboxBucketHeaderPresentation.presentation(for: .running), InboxBucketHeaderPresentation(showsDot: true, tone: .neutral))
        XCTAssertEqual(InboxBucketHeaderPresentation.presentation(for: .unreadDone), InboxBucketHeaderPresentation(showsDot: false, tone: .neutral))
        XCTAssertEqual(InboxBucketHeaderPresentation.presentation(for: .snoozed), InboxBucketHeaderPresentation(showsDot: false, tone: .neutral))

        // Inbox items: completedResult drops checkmark icon & unread dot, differentiates via semibold vs regular title.
        let unreadDone = InboxDecisionItem(
            id: "done-unread",
            threadID: "t1",
            kind: .completedResult,
            title: "Finished build",
            summary: "All green",
            sourceLabel: "mac-studio",
            ageLabel: "5m",
            requiresBiometricApproval: false,
            bucket: .unreadDone,
            isUnread: true
        )
        let unreadDonePres = InboxItemPresentation.presentation(for: unreadDone)
        XCTAssertNil(unreadDonePres.symbolName)
        XCTAssertEqual(unreadDonePres.tone, .neutral)
        XCTAssertFalse(unreadDonePres.showsUnreadDot)
        XCTAssertTrue(unreadDonePres.usesSemiboldTitle)

        let readDone = InboxDecisionItem(
            id: "done-read",
            threadID: "t1",
            kind: .completedResult,
            title: "Finished build",
            summary: "All green",
            sourceLabel: "mac-studio",
            ageLabel: "5m",
            requiresBiometricApproval: false,
            bucket: .unreadDone,
            isUnread: false
        )
        XCTAssertFalse(InboxItemPresentation.presentation(for: readDone).usesSemiboldTitle)

        let failure = InboxDecisionItem(
            id: "fail-1",
            threadID: "t2",
            kind: .runFailure,
            title: "Build failed",
            summary: "Exit 1",
            sourceLabel: "mac-studio",
            ageLabel: "2m",
            requiresBiometricApproval: false,
            bucket: .snoozed,
            isUnread: false
        )
        XCTAssertEqual(InboxItemPresentation.presentation(for: failure).tone, .neutral)
    }

    func testP1_1_And_P1_2_NoChromaticRunningFailedCompletedOrIdleNoise() throws {
        let threadsComponents = try readSource("Features/Threads/ThreadsComponents.swift")
        let threadRowCardSection = threadsComponents
            .components(separatedBy: "public struct ThreadRowCard")
            .dropFirst()
            .first?
            .components(separatedBy: "public struct NewThreadComposeSheetView")
            .first ?? threadsComponents
        XCTAssertFalse(threadRowCardSection.contains("palette.statusOnline"), "Thread rows must not use green statusOnline")
        XCTAssertFalse(threadRowCardSection.contains("palette.danger"), "Failed thread rows must stay neutral ink, never red")

        let botsComponents = try readSource("Features/Bots/BotsComponents.swift")
        XCTAssertFalse(botsComponents.contains("palette.statusOnline"), "Working bots must not use green statusOnline")
        XCTAssertFalse(botsComponents.contains("return \"Idle\""), "Default idle bots must be silent (PHIL-02)")

        let inboxComponents = try readSource("Features/Inbox/InboxComponents.swift")
        XCTAssertFalse(inboxComponents.contains("palette.statusOnline"), "Running inbox rows/headers must not use green statusOnline")
        XCTAssertFalse(inboxComponents.contains("palette.danger"), "Failed run inbox items must stay neutral ink, never red")
        XCTAssertFalse(inboxComponents.contains("\"checkmark.circle\""), "Completed inbox rows must drop checkmark.circle badge (PHIL-02)")

        let libraryComponents = try readSource("Features/Library/LibraryComponents.swift")
        XCTAssertFalse(
            libraryComponents.contains("Volatile cache cleared.") && libraryComponents.contains("palette.statusOnline.color)\n                    .goatTabularDigits()"),
            "Cache cleared notice must use neutral ink, not green statusOnline"
        )
    }

    func testP1_3_OpaqueDockSafeAreaInsetNoMedallionAndNoNestedCardBorders() throws {
        let shellSource = try readSource("Features/Workspace/WorkspaceShellView.swift")
        XCTAssertFalse(shellSource.contains(".ultraThinMaterial"), "Floating dock must be opaque by default (INV-06)")
        XCTAssertFalse(shellSource.contains(".padding(.bottom, 74)"), "Shell must use safeAreaInset instead of hardcoded 74pt padding")
        XCTAssertTrue(shellSource.contains(".safeAreaInset(edge: .bottom"), "Shell must reserve bottom dock clearance via safeAreaInset")

        let botsComponents = try readSource("Features/Bots/BotsComponents.swift")
        XCTAssertFalse(
            botsComponents.contains(".clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))"),
            "Bot avatar must not be wrapped in a medallion backing"
        )

        let inboxComponents = try readSource("Features/Inbox/InboxComponents.swift")
        XCTAssertFalse(inboxComponents.contains("strokeBorder"), "InboxDecisionCard must not nest strokeBorder controls inside a bordered card")

        let pairingSheetSource = try readSource("Features/Pairing/PairingSheetView.swift")
        XCTAssertFalse(pairingSheetSource.contains("strokeBorder"), "PairingSheetView must not nest bordered TextFields inside bordered pairing cards")
        XCTAssertFalse(pairingSheetSource.contains("GoatRouteBadge("), "PairingSheetView must use borderless GoatCardRouteBadge inside cards")

        let pairingComponentsSource = try readSource("Features/Pairing/PairingComponents.swift")
        XCTAssertFalse(pairingComponentsSource.contains("GoatRouteBadge("), "MachineSwitcherSheetView must use borderless GoatCardRouteBadge inside cards")
        XCTAssertFalse(pairingComponentsSource.contains("GoatSecondaryButton("), "Pairing cards must use borderless GoatCardActionButton inside cards")

        let libraryComponentsSource = try readSource("Features/Library/LibraryComponents.swift")
        XCTAssertFalse(libraryComponentsSource.contains("GoatRouteBadge("), "ConnectedMachinesSettingsCard must use borderless GoatCardRouteBadge inside cards")
        XCTAssertFalse(libraryComponentsSource.contains("GoatSecondaryButton("), "Library cards must use borderless GoatCardActionButton inside cards")

        let cardPrimitivesSource = try readSource("Features/Workspace/WorkspaceCardPrimitives.swift")
        let routeBadgeSection = cardPrimitivesSource
            .components(separatedBy: "struct GoatCardRouteBadge")
            .dropFirst()
            .first ?? ""
        XCTAssertTrue(routeBadgeSection.contains(".lineLimit(1)"), "GoatCardRouteBadge must stay single-line on 390pt iPhone")
        XCTAssertTrue(routeBadgeSection.contains(".fixedSize(horizontal: true, vertical: false)"), "GoatCardRouteBadge must resist horizontal compression wrapping")
        XCTAssertTrue(routeBadgeSection.contains(".layoutPriority(1)"), "GoatCardRouteBadge must hold layout priority so long host strings truncate first")
    }

    @MainActor
    func testP1_4_And_P1_5_InvariantSilhouetteUnifiedGrammarAndCleanCopy() async throws {
        let inboxTabSource = try readSource("Features/Inbox/InboxTabView.swift")
        XCTAssertFalse(
            inboxTabSource.contains("if let items = workspace.snapshot?.inboxItems"),
            "Inbox bucket filter bar must render unconditionally to keep invariant silhouette (PHIL-04)"
        )

        let threadsComponents = try readSource("Features/Threads/ThreadsComponents.swift")
        XCTAssertFalse(threadsComponents.contains("if !machines.isEmpty"), "Threads host filter slot must remain invariant (PHIL-04)")
        XCTAssertFalse(threadsComponents.contains("GoatFilterChip"), "Threads filter bar must use unified Menu grammar (PHIL-05)")

        let libraryComponents = try readSource("Features/Library/LibraryComponents.swift")
        XCTAssertFalse(libraryComponents.contains("GoatFilterChip"), "Settings cards must use unified flat choice rows (PHIL-05)")
        XCTAssertTrue(libraryComponents.contains("GoatFlatChoiceRow"))

        let botsTabSource = try readSource("Features/Bots/BotsTabView.swift")
        XCTAssertFalse(
            botsTabSource.contains("OwnedAgentsOnly"),
            "User-facing copy must not expose internal identifier OwnedAgentsOnly"
        )

        let pairingSheetSource = try readSource("Features/Pairing/PairingSheetView.swift")
        XCTAssertFalse(
            pairingSheetSource.contains("Point the camera"),
            "Pairing sheet must not tell users to point a camera when no scanner exists"
        )

        let pairingVM = PairingViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        await pairingVM.submitQRPayload()
        if case .failed(let message) = pairingVM.submissionState {
            XCTAssertFalse(message.localizedCaseInsensitiveContains("scan"))
        } else {
            XCTFail("Expected empty QR payload validation error")
        }
    }

    // MARK: - C-Gate Review R1 Regression Proofs

    @MainActor
    func testCGateR1_PostDecisionRefreshFailurePreservesLoadedSnapshotAndBanner() async {
        let client = FailingPostResolveRefreshClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()
        let before = workspace.snapshot
        XCTAssertNotNil(before)

        // Decision RPC succeeds, then follow-up refresh() fails -> snapshot MUST stay loaded with banner.
        await workspace.resolveDecision(id: "dec-ask-2", action: .approve)
        XCTAssertEqual(workspace.snapshot, before, "Post-decision refresh failure must preserve loaded snapshot")
        XCTAssertEqual(workspace.connectionBannerMessage, "Transient refresh error after resolve")
    }

    @MainActor
    func testCGateR1_CancelAndReopenDuringInFlightLaunchDoesNotClobberNewDraftOrNavigateStaleThread() async {
        let client = PausableLaunchClient()
        let threadsVM = ThreadsViewModel()
        let botsVM = BotsViewModel()
        let bot = PreviewGoatCoreFixtures.sampleBots[0]

        // 1. ThreadsViewModel race: launch -> cancel + reopen -> type new draft -> stale response returns
        threadsVM.beginNewThreadCompose(defaultBot: bot)
        threadsVM.composePromptText = "Stale first prompt"
        let staleThreadTask = Task { @MainActor in
            await threadsVM.submitNewThread(using: client)
        }
        await client.waitUntilLaunchPaused()

        threadsVM.cancelNewThreadCompose()
        threadsVM.beginNewThreadCompose(defaultBot: bot)
        threadsVM.composePromptText = "Fresh second draft"

        client.resumePausedLaunch()
        let staleThreadResult = await staleThreadTask.value
        XCTAssertNil(staleThreadResult, "Cancelled launch must not return a stale thread to navigate to")
        XCTAssertTrue(threadsVM.isNewThreadSheetPresented, "Reopened compose sheet must remain open")
        XCTAssertEqual(threadsVM.composePromptText, "Fresh second draft", "Stale launch must not wipe newer draft")

        // 2. BotsViewModel race: quick launch -> cancel + reopen -> type new draft -> stale response returns
        botsVM.beginQuickLaunch(for: bot)
        botsVM.quickPromptText = "Stale bot prompt"
        let staleBotTask = Task { @MainActor in
            await botsVM.submitQuickLaunch(using: client)
        }
        await client.waitUntilLaunchPaused()

        botsVM.cancelQuickLaunch()
        botsVM.beginQuickLaunch(for: bot)
        botsVM.quickPromptText = "Fresh bot draft"

        client.resumePausedLaunch()
        let staleBotResult = await staleBotTask.value
        XCTAssertNil(staleBotResult, "Cancelled bot launch must not return a stale thread")
        XCTAssertEqual(botsVM.launchingBot?.id, bot.id)
        XCTAssertEqual(botsVM.quickPromptText, "Fresh bot draft", "Stale bot launch must not wipe newer draft")
    }

    @MainActor
    func testCGateR2_ReviewerBotCrossHostUniqueThreadResolvesThreadOwnerAndLoadsCleanly() async {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()

        // Default PreviewGoatCoreFixtures: Reviewer is on macbookpro2, but its activeThreadID ("thr-keychain")
        // is uniquely owned by mac-studio. Must resolve "mac-studio" and load cleanly without rejection!
        guard let reviewer = workspace.snapshot?.bots.first(where: { $0.id == "bot-review" }),
              let threadID = reviewer.activeThreadID else {
            return XCTFail("Missing bot-review fixture")
        }
        XCTAssertEqual(reviewer.machineName, "macbookpro2")
        let resolvedMachine = workspace.resolvedMachineID(for: reviewer, threadID: threadID)
        XCTAssertEqual(resolvedMachine, "mac-studio")

        workspace.openThread(id: threadID, machineID: resolvedMachine)
        let detailVM = workspace.detailViewModel(for: threadID)
        await detailVM.load()
        XCTAssertTrue(detailVM.isDetailLoaded, "Cross-host unique thread linked by Reviewer must load cleanly")
        XCTAssertEqual(detailVM.machineID, "mac-studio")
    }

    @MainActor
    func testCGateR2_LibraryPullRequestDiffTargetRequiresUniqueExactTokenMatchAndRejectsPrefixOrAmbiguousMatches() {
        let base = PreviewGoatCoreFixtures.sampleSnapshot
        let activePRThread = ThreadSummary(
            id: "thr-pr-6419-live",
            title: "Verify PR #6419 on feat/auth-v2",
            projectName: "goat",
            machineName: "mac-studio",
            previewText: "Ready for review",
            updatedRelativeLabel: "2m",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            machineID: "mac-studio"
        )
        let ambiguousA = ThreadSummary(
            id: "thr-ambig-a",
            title: "Investigate #777 regression",
            projectName: "goat",
            machineName: "mac-studio",
            previewText: "Part A",
            updatedRelativeLabel: "3m",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            machineID: "mac-studio"
        )
        let ambiguousB = ThreadSummary(
            id: "thr-ambig-b",
            title: "Follow-up on #777 tests",
            projectName: "goat",
            machineName: "mac-studio",
            previewText: "Part B",
            updatedRelativeLabel: "4m",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            machineID: "mac-studio"
        )
        let snapshot = WorkspaceSnapshot(
            accountInitials: base.accountInitials,
            activeMachine: base.activeMachine,
            machines: base.machines,
            bots: base.bots,
            threads: base.threads + [activePRThread, ambiguousA, ambiguousB],
            inboxItems: base.inboxItems,
            librarySections: base.librarySections
        )

        func makePR(number: UInt64, headRef: String, commentPath: String? = nil, url: String? = nil) -> PrDetailItem {
            PrDetailItem(
                summary: PrSummaryItem(
                    prID: "pr-\(number)",
                    repo: "goat-si/goat",
                    number: number,
                    title: "PR \(number)",
                    author: "jun",
                    state: .open,
                    mergeable: .mergeable,
                    headRef: headRef,
                    baseRef: "goat2",
                    headSHA: "abcdef1234567",
                    checkRollup: PrCheckRollupItem(state: .passing, total: 1, passed: 1, failed: 0, pending: 0),
                    changedFilesCount: 2
                ),
                body: "",
                url: url,
                reviewComments: commentPath.map {
                    [PrReviewCommentItem(commentID: "c1", author: "reviewer", body: "Note", path: $0, line: 10)]
                } ?? []
            )
        }

        // 1. Prefix collision #641 MUST NOT match #6419!
        let pr641 = makePR(number: 641, headRef: "feat/unrelated", url: "https://github.com/goat-si/goat/pull/641")
        if case .unavailable(let message, let url) = LibraryViewModel.resolveDiffTarget(for: pr641, in: snapshot) {
            XCTAssertTrue(message.contains("#641"))
            XCTAssertEqual(url?.absoluteString, "https://github.com/goat-si/goat/pull/641")
        } else {
            XCTFail("PR #641 must not substring-match #6419")
        }

        // 2. Branch prefix collision "feat/auth" MUST NOT match "feat/auth-v2"!
        let branchPrefixPR = makePR(number: 800, headRef: "feat/auth")
        if case .unavailable = LibraryViewModel.resolveDiffTarget(for: branchPrefixPR, in: snapshot) {
            // expected
        } else {
            XCTFail("Branch prefix feat/auth must not match feat/auth-v2")
        }

        // 3. Ambiguous multi-thread match (#777 appears in 2 active threads) -> MUST return .unavailable!
        let ambiguousPR = makePR(number: 777, headRef: "feat/ambiguous")
        if case .unavailable = LibraryViewModel.resolveDiffTarget(for: ambiguousPR, in: snapshot) {
            // expected
        } else {
            XCTFail("Ambiguous multi-thread PR #777 match must return .unavailable")
        }

        // 4. Archived thread alone (without activePRThread) MUST NOT be bound as live branch diff!
        let archivedOnlyPR = makePR(number: 6419, headRef: "feat/m2b-identity")
        if case .unavailable = LibraryViewModel.resolveDiffTarget(for: archivedOnlyPR, in: base) {
            // expected (thr-archived-m2a is archived)
        } else {
            XCTFail("Archived thread must not bind PR #6419 diff")
        }

        // 5. Unique active whole-token match (#6419 + feat/auth-v2) -> resolves .linkedThread + initialFilePath!
        let exactUniquePR = makePR(
            number: 6419,
            headRef: "feat/auth-v2",
            commentPath: "apps/mobile-ios/Sources/App/GoatAppIdentity.swift"
        )
        XCTAssertEqual(
            LibraryViewModel.resolveDiffTarget(for: exactUniquePR, in: snapshot),
            .linkedThread(
                threadID: "thr-pr-6419-live",
                initialFilePath: "apps/mobile-ios/Sources/App/GoatAppIdentity.swift"
            )
        )
    }

    @MainActor
    func testCGateR2_PostLaunchNavigationRespectsUserTabHostAndThreadSwitches() async {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()

        let created = ThreadSummary(
            id: "thr-launched-1",
            title: "Launched",
            projectName: "goat",
            machineName: "mac-studio",
            previewText: "Hi",
            updatedRelativeLabel: "Now",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            machineID: "mac-studio"
        )

        // 1. User switched tabs during await -> must NOT hijack navigation.
        workspace.selectedTab = .inbox
        XCTAssertFalse(
            workspace.openLaunchedThreadIfContextUnchanged(
                created,
                expectedTab: .threads,
                expectedActiveMachineID: "mac-studio",
                expectedSelectedThreadID: nil,
                expectedSelectedThreadMachineID: nil
            )
        )
        XCTAssertNil(workspace.selectedThreadID)

        // 2. User switched active machine during await -> must NOT hijack navigation.
        workspace.selectedTab = .threads
        await workspace.selectMachine(id: "macbookpro2")
        XCTAssertEqual(workspace.snapshot?.activeMachine?.id, "macbookpro2")
        XCTAssertFalse(
            workspace.openLaunchedThreadIfContextUnchanged(
                created,
                expectedTab: .threads,
                expectedActiveMachineID: "mac-studio",
                expectedSelectedThreadID: nil,
                expectedSelectedThreadMachineID: nil
            )
        )
        XCTAssertNil(workspace.selectedThreadID)

        // 3. User switched all-host selection from (mac-studio, thr-shared) to (macbookpro2, thr-shared) -> must NOT hijack!
        await workspace.selectMachine(id: "mac-studio")
        workspace.openThread(id: "thr-keychain", machineID: "macbookpro2")
        XCTAssertFalse(
            workspace.openLaunchedThreadIfContextUnchanged(
                created,
                expectedTab: .threads,
                expectedActiveMachineID: "mac-studio",
                expectedSelectedThreadID: "thr-keychain",
                expectedSelectedThreadMachineID: "mac-studio"
            )
        )
        XCTAssertEqual(workspace.selectedThreadID, "thr-keychain")
        XCTAssertEqual(workspace.selectedThreadMachineID, "macbookpro2")

        // 4. Context completely unchanged -> navigates cleanly with created.machineID.
        workspace.selectedThreadID = nil
        workspace.selectedThreadMachineID = nil
        XCTAssertTrue(
            workspace.openLaunchedThreadIfContextUnchanged(
                created,
                expectedTab: .threads,
                expectedActiveMachineID: "mac-studio",
                expectedSelectedThreadID: nil,
                expectedSelectedThreadMachineID: nil
            )
        )
        XCTAssertEqual(workspace.selectedThreadID, "thr-launched-1")
        XCTAssertEqual(workspace.selectedThreadMachineID, "mac-studio")
    }

    @MainActor
    func testCGateR1_DuplicateThreadIDAcrossHostsDisambiguatesByBotHostAndEndToEndNewThreadDetailLoad() async {
        let hostA = MachineSummary(
            id: "env-host-a",
            name: "Mac Studio",
            transportLabel: "Direct LAN",
            status: .online,
            activeThreadCount: 1
        )
        let hostB = MachineSummary(
            id: "env-host-b",
            name: "MacBook Pro",
            transportLabel: "Tailscale Direct",
            status: .online,
            activeThreadCount: 1
        )
        let botB = BotRosterItem(
            id: "bot-b",
            name: "Reviewer",
            roleSummary: "Host B reviewer",
            machineName: "MacBook Pro",
            activityState: .idle,
            needsYou: false,
            unreadCount: 0,
            activeThreadID: "thr-shared-id"
        )
        let threadOnA = ThreadSummary(
            id: "thr-shared-id",
            title: "Thread on Host A",
            projectName: "goat",
            machineName: "Mac Studio",
            previewText: "Host A",
            updatedRelativeLabel: "1m",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-host-a"
        )
        let threadOnB = ThreadSummary(
            id: "thr-shared-id",
            title: "Thread on Host B",
            projectName: "goat",
            machineName: "MacBook Pro",
            previewText: "Host B",
            updatedRelativeLabel: "2m",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-host-b"
        )
        let snapshot = WorkspaceSnapshot(
            accountInitials: "J",
            activeMachine: hostA,
            machines: [hostA, hostB],
            bots: [botB],
            threads: [threadOnA, threadOnB],
            inboxItems: [],
            librarySections: []
        )
        let client = CanonicalMachineIDLaunchClient(snapshot: snapshot)
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()

        // Must resolve env-host-b (matching botB's host), NOT env-host-a (first matching threadID alone).
        XCTAssertEqual(
            workspace.resolvedMachineID(for: botB, threadID: "thr-shared-id"),
            "env-host-b"
        )

        // End-to-end: launch new thread on host where id != name -> refresh -> open -> load detail cleanly.
        let threadsVM = ThreadsViewModel()
        threadsVM.beginNewThreadCompose(defaultBot: botB)
        threadsVM.composePromptText = "Verify host B launch"
        guard let created = await threadsVM.submitNewThread(using: client) else {
            return XCTFail("Expected created thread")
        }
        XCTAssertEqual(created.machineID, "env-host-b")

        await workspace.refresh()
        workspace.openThread(id: created.id, machineID: created.machineID)
        let detailVM = workspace.detailViewModel(for: created.id)
        await detailVM.load()
        XCTAssertTrue(detailVM.isDetailLoaded, "Newly launched thread must load cleanly on canonical machineID")
        XCTAssertEqual(detailVM.machineID, "env-host-b")
    }
}

// MARK: - Test Doubles for C-Gate R1 Regressions

private final class FailingPostResolveRefreshClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let inner = PreviewGoatCoreClient()
    private let lock = NSLock()
    private var failNextLoad: Bool = false

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        let shouldFail = lock.withLock { () -> Bool in
            if failNextLoad {
                failNextLoad = false
                return true
            }
            return false
        }
        if shouldFail {
            throw GoatCoreError.rpcFailure(message: "Transient refresh error after resolve")
        }
        return try await inner.loadWorkspaceSnapshot()
    }

    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        try await inner.resolveDecision(decisionID: decisionID, action: action)
        lock.withLock { failNextLoad = true }
    }

    func selectMachine(id: String) async throws -> WorkspaceSnapshot { try await inner.selectMachine(id: id) }
    func reconnectMachine(id: String) async throws -> MachineSummary { try await inner.reconnectMachine(id: id) }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { try await inner.removeMachine(id: id) }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try await inner.pairMachine(input: input) }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { try await inner.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID) }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try await inner.searchThreads(query: query) }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { try await inner.setThreadPinned(threadID: threadID, isPinned: isPinned) }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { try await inner.setThreadArchived(threadID: threadID, isArchived: isArchived) }
    func answerDecision(decisionID: String, answer: String) async throws { try await inner.answerDecision(decisionID: decisionID, answer: answer) }
    func snoozeInboxItem(itemID: String, durationLabel: String) async throws { try await inner.snoozeInboxItem(itemID: itemID, durationLabel: durationLabel) }
    func unsnoozeInboxItem(itemID: String) async throws { try await inner.unsnoozeInboxItem(itemID: itemID) }
    func markInboxItemRead(itemID: String) async throws { try await inner.markInboxItemRead(itemID: itemID) }
    func markAllInboxRead() async throws { try await inner.markAllInboxRead() }
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { try await inner.loadThreadDetail(threadID: threadID, machineID: machineID) }
    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { try await inner.sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration) }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try await inner.stopThreadRun(threadID: threadID) }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { try await inner.updateComposerConfiguration(threadID: threadID, configuration: configuration) }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { try await inner.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments) }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { try await inner.retryOutboxMessage(entryID: entryID) }
    func cancelOutboxMessage(entryID: String) async throws { try await inner.cancelOutboxMessage(entryID: entryID) }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { try await inner.loadLibrarySettings(identity: identity) }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { try await inner.updateNotificationPrivacy(mode) }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { try await inner.updateAppearancePreference(preference) }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { try await inner.clearVolatileCache() }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { try await inner.loadDiffSnapshot(threadID: threadID, scope: scope) }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { try await inner.loadDiffFile(threadID: threadID, scope: scope, path: path) }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { try await inner.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path) }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { try await inner.loadDiffReviewComments(threadID: threadID, path: path) }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { try await inner.loadFilesSnapshot(threadID: threadID, dirPath: dirPath) }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { try await inner.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded) }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { try await inner.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine) }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { try await inner.searchFiles(threadID: threadID, query: query, limit: limit) }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { try await inner.invalidateFilePath(threadID: threadID, path: path) }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { try await inner.loadTerminalSnapshot(threadID: threadID) }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await inner.selectTerminalSession(sessionID: sessionID) }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { try await inner.createTerminalSession(threadID: threadID, cwd: cwd, title: title) }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { try await inner.sendTerminalInput(sessionID: sessionID, input: input) }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { try await inner.clearTerminalScrollback(sessionID: sessionID) }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { try await inner.reconnectTerminalSession(sessionID: sessionID) }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await inner.closeTerminalSession(sessionID: sessionID) }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { try await inner.loadPullRequests(filter: filter) }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { try await inner.loadPullRequestDetail(prID: prID) }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { try await inner.setPullRequestWatched(prID: prID, watched: watched) }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { try await inner.performPullRequestAction(prID: prID, action: action) }
}

private final class PausableLaunchClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let inner = PreviewGoatCoreClient()
    private let lock = NSLock()
    private var launchGate: CheckedContinuation<Void, Never>?
    private var pausedWaiter: CheckedContinuation<Void, Never>?
    private var isPaused: Bool = false
    private var resumeEarly: Bool = false

    func waitUntilLaunchPaused() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let already = lock.withLock { () -> Bool in
                if isPaused { return true }
                pausedWaiter = continuation
                return false
            }
            if already {
                continuation.resume()
            }
        }
    }

    func resumePausedLaunch() {
        let gate = lock.withLock { () -> CheckedContinuation<Void, Never>? in
            if let current = launchGate {
                launchGate = nil
                isPaused = false
                return current
            }
            resumeEarly = true
            return nil
        }
        gate?.resume()
    }

    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let (shouldResume, waiter) = lock.withLock { () -> (Bool, CheckedContinuation<Void, Never>?) in
                let w = pausedWaiter
                pausedWaiter = nil
                if resumeEarly {
                    resumeEarly = false
                    isPaused = false
                    return (true, w)
                }
                isPaused = true
                launchGate = continuation
                return (false, w)
            }
            waiter?.resume()
            if shouldResume {
                continuation.resume()
            }
        }
        return try await inner.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID)
    }

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { try await inner.loadWorkspaceSnapshot() }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot { try await inner.selectMachine(id: id) }
    func reconnectMachine(id: String) async throws -> MachineSummary { try await inner.reconnectMachine(id: id) }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { try await inner.removeMachine(id: id) }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try await inner.pairMachine(input: input) }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try await inner.searchThreads(query: query) }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { try await inner.setThreadPinned(threadID: threadID, isPinned: isPinned) }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { try await inner.setThreadArchived(threadID: threadID, isArchived: isArchived) }
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { try await inner.resolveDecision(decisionID: decisionID, action: action) }
    func answerDecision(decisionID: String, answer: String) async throws { try await inner.answerDecision(decisionID: decisionID, answer: answer) }
    func snoozeInboxItem(itemID: String, durationLabel: String) async throws { try await inner.snoozeInboxItem(itemID: itemID, durationLabel: durationLabel) }
    func unsnoozeInboxItem(itemID: String) async throws { try await inner.unsnoozeInboxItem(itemID: itemID) }
    func markInboxItemRead(itemID: String) async throws { try await inner.markInboxItemRead(itemID: itemID) }
    func markAllInboxRead() async throws { try await inner.markAllInboxRead() }
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { try await inner.loadThreadDetail(threadID: threadID, machineID: machineID) }
    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { try await inner.sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration) }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try await inner.stopThreadRun(threadID: threadID) }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { try await inner.updateComposerConfiguration(threadID: threadID, configuration: configuration) }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { try await inner.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments) }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { try await inner.retryOutboxMessage(entryID: entryID) }
    func cancelOutboxMessage(entryID: String) async throws { try await inner.cancelOutboxMessage(entryID: entryID) }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { try await inner.loadLibrarySettings(identity: identity) }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { try await inner.updateNotificationPrivacy(mode) }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { try await inner.updateAppearancePreference(preference) }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { try await inner.clearVolatileCache() }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { try await inner.loadDiffSnapshot(threadID: threadID, scope: scope) }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { try await inner.loadDiffFile(threadID: threadID, scope: scope, path: path) }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { try await inner.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path) }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { try await inner.loadDiffReviewComments(threadID: threadID, path: path) }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { try await inner.loadFilesSnapshot(threadID: threadID, dirPath: dirPath) }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { try await inner.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded) }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { try await inner.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine) }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { try await inner.searchFiles(threadID: threadID, query: query, limit: limit) }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { try await inner.invalidateFilePath(threadID: threadID, path: path) }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { try await inner.loadTerminalSnapshot(threadID: threadID) }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await inner.selectTerminalSession(sessionID: sessionID) }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { try await inner.createTerminalSession(threadID: threadID, cwd: cwd, title: title) }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { try await inner.sendTerminalInput(sessionID: sessionID, input: input) }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { try await inner.clearTerminalScrollback(sessionID: sessionID) }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { try await inner.reconnectTerminalSession(sessionID: sessionID) }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await inner.closeTerminalSession(sessionID: sessionID) }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { try await inner.loadPullRequests(filter: filter) }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { try await inner.loadPullRequestDetail(prID: prID) }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { try await inner.setPullRequestWatched(prID: prID, watched: watched) }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { try await inner.performPullRequestAction(prID: prID, action: action) }
}

private final class CanonicalMachineIDLaunchClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let inner: PreviewGoatCoreClient
    private let lock = NSLock()
    private var snapshot: WorkspaceSnapshot
    private var detailsByKey: [String: ThreadDetailSnapshot] = [:]

    init(snapshot: WorkspaceSnapshot) {
        self.snapshot = snapshot
        self.inner = PreviewGoatCoreClient(snapshot: snapshot, page2Threads: [], messagesByThreadID: [:])
    }

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        lock.withLock { snapshot }
    }

    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary {
        try lock.withLock {
            guard let bot = snapshot.bots.first(where: { $0.id == botID }) else {
                throw GoatCoreError.rpcFailure(message: "Bot not found")
            }
            let canonicalID = snapshot.machines.first(where: { $0.name == bot.machineName || $0.id == bot.machineName })?.id ?? bot.machineName
            let created = ThreadSummary(
                id: "thr-new-\(snapshot.threads.count + 1)",
                title: prompt,
                projectName: "goat",
                machineName: bot.machineName,
                previewText: prompt,
                updatedRelativeLabel: "Now",
                runState: .running,
                unreadCount: 0,
                isPinned: false,
                machineID: canonicalID
            )
            snapshot = WorkspaceSnapshot(
                accountInitials: snapshot.accountInitials,
                activeMachine: snapshot.activeMachine,
                machines: snapshot.machines,
                bots: snapshot.bots,
                threads: [created] + snapshot.threads,
                inboxItems: snapshot.inboxItems,
                librarySections: snapshot.librarySections
            )
            detailsByKey["\(canonicalID)::\(created.id)"] = ThreadDetailSnapshot(
                summary: created,
                messages: [
                    ThreadMessageItem(id: "m1", role: .user, authorLabel: "You", body: prompt, timestampLabel: "Now", isStreaming: false),
                ],
                activeModelLabel: "Claude Opus 4.6",
                composerConfig: ComposerConfiguration(modelID: "claude-opus-4-6", modelLabel: "Claude Opus 4.6", effort: .high, mode: .auto),
                availableModels: PreviewGoatCoreFixtures.sampleModels,
                autocompleteItems: []
            )
            return created
        }
    }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        try lock.withLock {
            guard let machineID, let detail = detailsByKey["\(machineID)::\(threadID)"] else {
                throw GoatCoreError.rpcFailure(message: "Missing thread \(threadID) for machine \(machineID ?? "nil")")
            }
            return detail
        }
    }

    func selectMachine(id: String) async throws -> WorkspaceSnapshot { try await inner.selectMachine(id: id) }
    func reconnectMachine(id: String) async throws -> MachineSummary { try await inner.reconnectMachine(id: id) }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { try await inner.removeMachine(id: id) }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try await inner.pairMachine(input: input) }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try await inner.searchThreads(query: query) }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { try await inner.setThreadPinned(threadID: threadID, isPinned: isPinned) }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { try await inner.setThreadArchived(threadID: threadID, isArchived: isArchived) }
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { try await inner.resolveDecision(decisionID: decisionID, action: action) }
    func answerDecision(decisionID: String, answer: String) async throws { try await inner.answerDecision(decisionID: decisionID, answer: answer) }
    func snoozeInboxItem(itemID: String, durationLabel: String) async throws { try await inner.snoozeInboxItem(itemID: itemID, durationLabel: durationLabel) }
    func unsnoozeInboxItem(itemID: String) async throws { try await inner.unsnoozeInboxItem(itemID: itemID) }
    func markInboxItemRead(itemID: String) async throws { try await inner.markInboxItemRead(itemID: itemID) }
    func markAllInboxRead() async throws { try await inner.markAllInboxRead() }
    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { try await inner.sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration) }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try await inner.stopThreadRun(threadID: threadID) }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { try await inner.updateComposerConfiguration(threadID: threadID, configuration: configuration) }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { try await inner.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments) }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { try await inner.retryOutboxMessage(entryID: entryID) }
    func cancelOutboxMessage(entryID: String) async throws { try await inner.cancelOutboxMessage(entryID: entryID) }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { try await inner.loadLibrarySettings(identity: identity) }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { try await inner.updateNotificationPrivacy(mode) }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { try await inner.updateAppearancePreference(preference) }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { try await inner.clearVolatileCache() }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { try await inner.loadDiffSnapshot(threadID: threadID, scope: scope) }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { try await inner.loadDiffFile(threadID: threadID, scope: scope, path: path) }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { try await inner.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path) }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { try await inner.loadDiffReviewComments(threadID: threadID, path: path) }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { try await inner.loadFilesSnapshot(threadID: threadID, dirPath: dirPath) }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { try await inner.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded) }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { try await inner.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine) }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { try await inner.searchFiles(threadID: threadID, query: query, limit: limit) }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { try await inner.invalidateFilePath(threadID: threadID, path: path) }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { try await inner.loadTerminalSnapshot(threadID: threadID) }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await inner.selectTerminalSession(sessionID: sessionID) }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { try await inner.createTerminalSession(threadID: threadID, cwd: cwd, title: title) }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { try await inner.sendTerminalInput(sessionID: sessionID, input: input) }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { try await inner.clearTerminalScrollback(sessionID: sessionID) }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { try await inner.reconnectTerminalSession(sessionID: sessionID) }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await inner.closeTerminalSession(sessionID: sessionID) }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { try await inner.loadPullRequests(filter: filter) }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { try await inner.loadPullRequestDetail(prID: prID) }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { try await inner.setPullRequestWatched(prID: prID, watched: watched) }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { try await inner.performPullRequestAction(prID: prID, action: action) }
}
