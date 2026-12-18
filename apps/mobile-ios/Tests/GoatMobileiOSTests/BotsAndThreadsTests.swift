import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class BotsAndThreadsTests: XCTestCase {
    @MainActor
    func testBotsSearchOwnedAgentsOnlyFilterAndQuickPromptLaunch() async {
        let client = PreviewGoatCoreClient()
        let botsVM = BotsViewModel()
        let bots = PreviewGoatCoreFixtures.sampleBots

        XCTAssertEqual(botsVM.filteredBots(from: bots).count, 3)
        XCTAssertEqual(botsVM.activeWorkingCount(in: bots), 1)
        XCTAssertEqual(botsVM.scheduledCount(in: bots), 2)

        // OwnedAgentsOnly filters out shared Release Watcher bot
        botsVM.ownedAgentsOnly = true
        let owned = botsVM.filteredBots(from: bots)
        XCTAssertEqual(owned.count, 2)
        XCTAssertTrue(owned.allSatisfy(\.isOwnedAgent))

        // Search matches schedule cadence too
        botsVM.ownedAgentsOnly = false
        botsVM.searchQuery = "Every 30m"
        XCTAssertEqual(botsVM.filteredBots(from: bots).map(\.id), ["bot-main"])

        // Quick-prompt empty guard + valid launch creating new thread
        botsVM.beginQuickLaunch(for: bots[0])
        botsVM.quickPromptText = "   "
        let failedLaunch = await botsVM.submitQuickLaunch(using: client)
        XCTAssertNil(failedLaunch)
        if case .failed(let msg) = botsVM.quickLaunchState {
            XCTAssertTrue(msg.contains("prompt"))
        } else {
            XCTFail("Expected failed launch for empty prompt")
        }

        botsVM.quickPromptText = "Run full iOS simulator verification"
        let created = await botsVM.submitQuickLaunch(using: client)
        XCTAssertNotNil(created)
        XCTAssertEqual(created?.runState, .running)
        XCTAssertNil(botsVM.launchingBot)
    }

    @MainActor
    func testThreadsSearchGroupingFiltersPinArchiveReverseStatesAndKeysetPagination() async {
        let client = PreviewGoatCoreClient()
        let threadsVM = ThreadsViewModel()

        // Initial FTS-ready search returns page 1 with cursor-page-2
        await threadsVM.executeSearch(using: client)
        XCTAssertTrue(threadsVM.hasMore)
        XCTAssertEqual(threadsVM.nextCursor, "cursor-page-2")
        let initialCount = threadsVM.pagedItems.count
        XCTAssertEqual(initialCount, 4) // 5 total sample threads, 1 is archived and excluded by default

        // Keyset pagination loads page 2 without duplicates and clears cursor
        await threadsVM.loadMore(using: client)
        XCTAssertFalse(threadsVM.hasMore)
        XCTAssertNil(threadsVM.nextCursor)
        XCTAssertEqual(threadsVM.pagedItems.count, 6)

        // Project grouping vs flat mode
        let groups = threadsVM.groupedByProject(from: threadsVM.pagedItems)
        XCTAssertEqual(groups.map(\.project), ["goat", "pen-node"])

        // OwnedAgentsOnly filter excludes shared nightly CI thread
        threadsVM.ownedAgentsOnly = true
        let ownedThreads = threadsVM.filteredThreads(from: threadsVM.pagedItems)
        XCTAssertFalse(ownedThreads.contains(where: { $0.id == "thr-ci-nightly" }))
        threadsVM.ownedAgentsOnly = false

        // Machine filter narrows to macbookpro2
        threadsVM.selectedMachineID = "macbookpro2"
        let machineThreads = threadsVM.filteredThreads(from: threadsVM.pagedItems)
        XCTAssertTrue(machineThreads.allSatisfy { $0.machineID == "macbookpro2" })
        threadsVM.selectedMachineID = nil

        // Pin -> Unpin reverse state
        guard let target = threadsVM.pagedItems.first(where: { $0.id == "thr-keychain" }) else {
            return XCTFail("Missing thr-keychain")
        }
        XCTAssertFalse(target.isPinned)
        let pinned = await threadsVM.togglePin(thread: target, using: client)
        XCTAssertEqual(pinned?.isPinned, true)
        let unpinned = await threadsVM.togglePin(thread: pinned!, using: client)
        XCTAssertEqual(unpinned?.isPinned, false)

        // Archive -> Unarchive reverse state
        let archived = await threadsVM.toggleArchive(thread: unpinned!, using: client)
        XCTAssertEqual(archived?.isArchived, true)
        threadsVM.filterScope = .archived
        await threadsVM.executeSearch(using: client)
        XCTAssertTrue(threadsVM.filteredThreads(from: threadsVM.pagedItems).contains(where: { $0.id == "thr-keychain" }))

        let restored = await threadsVM.toggleArchive(thread: archived!, using: client)
        XCTAssertEqual(restored?.isArchived, false)
        threadsVM.filterScope = .all
        await threadsVM.executeSearch(using: client)
        XCTAssertTrue(threadsVM.filteredThreads(from: threadsVM.pagedItems).contains(where: { $0.id == "thr-keychain" }))
    }
}
