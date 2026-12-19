import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class BotsAndThreadsTests: XCTestCase {
    @MainActor
    func testBotsRosterUsesRNSectionsAndStatusInsteadOfSearchOrQuickPrompt() {
        let suite = "bots.and.threads." + UUID().uuidString
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        defer { defaults.removePersistentDomain(forName: suite) }
        let bots = PreviewGoatCoreFixtures.sampleBots
        let botsVM = BotsViewModel(
            pinStore: UserDefaultsBotPinStore(defaults: defaults),
            computerID: "mac-studio"
        )
        XCTAssertEqual(
            botsVM.sections(for: bots).pinned.map(\.id),
            ["bot-main", "bot-review", "bot-ci-shared"]
        )
        XCTAssertTrue(botsVM.sections(for: bots).unpinned.isEmpty)
        XCTAssertEqual(BotStatusLine.resolve(bots[0], isMain: true).subtitle, "Needs you · \(bots[0].machineName)")
        XCTAssertEqual(BotStatusLine.resolve(bots[2], isMain: false).subtitle, "Needs you · cc-linux-01")
        botsVM.unpin(botID: "bot-review", in: bots)
        XCTAssertEqual(botsVM.sections(for: bots).pinned.map(\.id), ["bot-main", "bot-ci-shared"])
        XCTAssertEqual(botsVM.sections(for: bots).unpinned.map(\.id), ["bot-review"])
    }

    @MainActor
    func testThreadsPagingMachineFilterPinAndArchiveThroughTheNewList() async {
        let client = PreviewGoatCoreClient()
        let threadsVM = ThreadListFixtures.viewModel()
        let first = try? await client.loadWorkspaceSnapshot()
        guard let snapshot = first else { return XCTFail("Missing preview snapshot") }

        // Older threads page in after the snapshot's first page without duplicates.
        XCTAssertTrue(threadsVM.hasOlderThreads(snapshot: snapshot))
        await threadsVM.loadOlderThreads(snapshot: snapshot, client: client)
        XCTAssertFalse(threadsVM.hasOlderThreads(snapshot: snapshot))
        let all = threadsVM.allThreads(snapshot: snapshot)
        XCTAssertEqual(Set(all.map(\.id)).count, all.count)

        // The machine filter narrows the list to one machine.
        threadsVM.selectMachine("macbookpro2")
        let machineRows = threadsVM.layout(threads: all, selectedThreadID: nil).rows
        XCTAssertFalse(machineRows.isEmpty)
        XCTAssertTrue(machineRows.allSatisfy { $0.thread.machineID == "macbookpro2" })
        threadsVM.resetFilters()

        // Pin and archive run through the base client and leave the archived row out of the list.
        guard let row = threadsVM.layout(threads: all, selectedThreadID: nil).rows.first(where: { $0.id == "thr-keychain" }) else {
            return XCTFail("Missing thr-keychain")
        }
        let destinations = ThreadsTabDestinations(openMachines: {}, addConnection: {})
        await threadsVM.perform(.pin, on: row, client: client, destinations: destinations, refresh: {})
        let pinned = try? await client.loadWorkspaceSnapshot()
        XCTAssertEqual(pinned?.threads.first { $0.id == "thr-keychain" }?.isPinned, true)
        await threadsVM.perform(.archive, on: row, client: client, destinations: destinations, refresh: {})
        let archived = (try? await client.loadWorkspaceSnapshot())?.threads ?? []
        XCTAssertFalse(threadsVM.layout(threads: archived, selectedThreadID: nil).rows.contains { $0.id == "thr-keychain" })
        XCTAssertNil(threadsVM.alert)
    }
}
