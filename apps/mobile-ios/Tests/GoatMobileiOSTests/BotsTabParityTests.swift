import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class BotsTabParityTests: XCTestCase {
    private var suiteName: String?

    override func tearDown() {
        if let suiteName {
            UserDefaults().removePersistentDomain(forName: suiteName)
        }
        suiteName = nil
        super.tearDown()
    }

    func testDefaultPinsAreFirstThreeAndMainLeads() {
        let sections = BotRosterSections.resolve(entries: roster(memberCount: 10), customPinnedIds: nil, showAll: false)
        XCTAssertEqual(sections.defaultPinnedIds, ["main", "b1", "b2"])
        XCTAssertEqual(sections.pinned.map(\.id), ["main", "b1", "b2"])
        XCTAssertEqual(sections.visibleUnpinned.map(\.id), ["b3", "b4", "b5", "b6", "b7", "b8"])
        XCTAssertEqual(sections.hiddenCount, 2)
        XCTAssertTrue(sections.collapsible)
        XCTAssertTrue(sections.canPinMore)
        XCTAssertEqual(sections.unpinned.map(\.id), ["b3", "b4", "b5", "b6", "b7", "b8", "b9", "b10"])
    }

    func testCustomPinsKeepRosterOrderAndCapAtSix() {
        let custom = ["b9", "b2", "b7", "b1", "b5", "b3", "b4"]
        let sections = BotRosterSections.resolve(entries: roster(memberCount: 10), customPinnedIds: custom, showAll: true)
        XCTAssertEqual(sections.pinned.map(\.id), ["main", "b1", "b2", "b3", "b4", "b5"])
        XCTAssertFalse(sections.canPinMore)
        XCTAssertEqual(sections.visibleUnpinned.map(\.id), ["b6", "b7", "b8", "b9", "b10"])
        XCTAssertEqual(sections.hiddenCount, 0)
    }

    func testEmptySavedListPinsOnlyMain() {
        let sections = BotRosterSections.resolve(entries: roster(memberCount: 10), customPinnedIds: [], showAll: false)
        XCTAssertEqual(sections.pinned.map(\.id), ["main"])
        XCTAssertEqual(sections.unpinned.count, 10)
    }

    func testShowMoreCountAndCollapsibleAtSevenUnpinned() {
        let seven = BotRosterSections.resolve(entries: roster(memberCount: 7), customPinnedIds: [], showAll: false)
        XCTAssertEqual(seven.unpinned.count, 7)
        XCTAssertTrue(seven.collapsible)
        XCTAssertEqual(seven.hiddenCount, 1)
        XCTAssertEqual(seven.visibleUnpinned.count, 6)
        let expanded = BotRosterSections.resolve(entries: roster(memberCount: 7), customPinnedIds: [], showAll: true)
        XCTAssertEqual(expanded.hiddenCount, 0)
        XCTAssertEqual(expanded.visibleUnpinned.count, 7)
        let six = BotRosterSections.resolve(entries: roster(memberCount: 6), customPinnedIds: [], showAll: false)
        XCTAssertFalse(six.collapsible)
        XCTAssertEqual(six.hiddenCount, 0)
    }

    func testMainNotFirstStillLeadsThePinnedGrid() {
        let entries = [
            BotRosterEntry(id: "b1", kind: .member),
            BotRosterEntry(id: "bot-main", kind: .main),
            BotRosterEntry(id: "b2", kind: .member),
        ]
        let sections = BotRosterSections.resolve(entries: entries, customPinnedIds: nil, showAll: false)
        XCTAssertEqual(sections.pinned.map(\.id), ["bot-main", "b1", "b2"])
    }

    @MainActor
    func testPinsPersistPerMachineAndUnpinLastMemberStaysEmpty() {
        let store = isolatedStore()
        let bots = memberBots(10)
        let first = BotsViewModel(pinStore: store, computerID: "machine-a")
        first.pin(botID: "b9", in: bots)
        let reloaded = BotsViewModel(pinStore: store, computerID: "machine-a")
        XCTAssertTrue(reloaded.sections(for: bots).pinned.map(\.id).contains("b9"))
        let other = BotsViewModel(pinStore: store, computerID: "machine-b")
        XCTAssertNil(store.pinnedIDs(for: "machine-b"))
        XCTAssertFalse(other.sections(for: bots).pinned.map(\.id).contains("b9"))

        store.setPinnedIDs([], for: "machine-a")
        let chooser = BotsViewModel(pinStore: store, computerID: "machine-a")
        chooser.pin(botID: "b1", in: bots)
        XCTAssertEqual(store.pinnedIDs(for: "machine-a"), ["b1"])
        chooser.unpin(botID: "b1", in: bots)
        XCTAssertEqual(store.pinnedIDs(for: "machine-a"), [])
        let afterEmpty = BotsViewModel(pinStore: store, computerID: "machine-a")
        XCTAssertEqual(afterEmpty.sections(for: bots).pinned.map(\.id), ["main"])
    }

    func testCorruptPinJSONReadsAsNoChoice() {
        let defaults = isolatedDefaults()
        defaults.set(Data("not-json".utf8), forKey: UserDefaultsBotPinStore.storageKey)
        let store = UserDefaultsBotPinStore(defaults: defaults)
        XCTAssertNil(store.pinnedIDs(for: "machine-a"))
        defaults.set(Data("[]".utf8), forKey: UserDefaultsBotPinStore.storageKey)
        XCTAssertNil(UserDefaultsBotPinStore(defaults: defaults).pinnedIDs(for: "machine-a"))
    }

    func testSixtyFifthComputerEvictsTheOldest() {
        let store = isolatedStore()
        for index in 0...64 {
            store.setPinnedIDs(["b\(index)"], for: "c\(index)")
        }
        XCTAssertNil(store.pinnedIDs(for: "c0"))
        XCTAssertEqual(store.pinnedIDs(for: "c1"), ["b1"])
        XCTAssertEqual(store.pinnedIDs(for: "c64"), ["b64"])
        store.setPinnedIDs(["kept"], for: "c1")
        store.setPinnedIDs(["new"], for: "c65")
        XCTAssertNil(store.pinnedIDs(for: "c2"))
        XCTAssertEqual(store.pinnedIDs(for: "c1"), ["kept"])
    }

    func testBodyStateSelectsPairPendingAndStrips() {
        XCTAssertEqual(BotsBodyState.resolve(BotsBodyInput(phase: .loaded, machineCount: 0)), .pairCard)
        XCTAssertEqual(BotsBodyState.resolve(BotsBodyInput(phase: .failed("nope"), machineCount: 0)), .pairCard)

        guard case .pending(let pending) = BotsBodyState.resolve(BotsBodyInput(phase: .loading, machineCount: 0)) else {
            return XCTFail("loading with no snapshot is pending")
        }
        XCTAssertEqual(pending.facePlaceholders, BotRosterSections.defaultPinnedBots)
        XCTAssertEqual(pending.rowPlaceholders, 0)
        XCTAssertFalse(pending.showsMorePlaceholder)
        XCTAssertEqual(pending.syncingLine, "Syncing your bots and recent activity.")
        XCTAssertNil(pending.recovery)

        guard case .pending(let waited) = BotsBodyState.resolve(
            BotsBodyInput(phase: .idle, machineCount: 1, activeMachineName: "Studio", activeMachineOnline: true)
        ) else {
            return XCTFail("idle without a snapshot is pending")
        }
        XCTAssertEqual(waited.recovery?.delaySeconds, 8)
        XCTAssertEqual(waited.recovery?.label, "Manage machines")
        XCTAssertEqual(waited.recovery?.kind, .manageMachines)

        guard case .pending(let immediate) = BotsBodyState.resolve(
            BotsBodyInput(phase: .loading, machineCount: 2, retryPossible: false)
        ) else {
            return XCTFail("pending without an active machine offers recovery immediately")
        }
        XCTAssertEqual(immediate.recovery?.delaySeconds, 0)
        XCTAssertEqual(immediate.recovery?.label, "Manage machines")

        guard case .pending(let retry) = BotsBodyState.resolve(
            BotsBodyInput(
                phase: .loading,
                machineCount: 1,
                activeMachineName: "Studio",
                activeMachineOnline: false,
                retryPossible: true
            )
        ) else {
            return XCTFail("a failed load that can retry offers Try again at once")
        }
        XCTAssertEqual(retry.recovery?.delaySeconds, 0)
        XCTAssertEqual(retry.recovery?.label, "Try again")
        XCTAssertEqual(retry.recovery?.kind, .retry)

        guard case .roster(let offline?) = BotsBodyState.resolve(
            BotsBodyInput(phase: .loaded, hasSnapshot: true, machineCount: 2, onlineCount: 0)
        ) else {
            return XCTFail("machines with none online show the offline strip")
        }
        XCTAssertEqual(offline.title, "Paired machine is offline")
        XCTAssertEqual(offline.symbolName, "bolt.horizontal.circle")
        XCTAssertEqual(offline.recovery.label, "Manage machines")
        XCTAssertEqual(
            offline.message,
            "Check that GOAT Desktop is awake and reachable, or open Machines to inspect connection status."
        )

        guard case .roster(let active?) = BotsBodyState.resolve(
            BotsBodyInput(
                phase: .loaded,
                hasSnapshot: true,
                machineCount: 2,
                onlineCount: 1,
                activeMachineName: "Studio",
                activeMachineOnline: false
            )
        ) else {
            return XCTFail("an offline active machine names itself")
        }
        XCTAssertEqual(active.title, "Unavailable while Studio is offline")
        XCTAssertEqual(active.recovery.kind, .manageMachines)

        guard case .roster(let failed?) = BotsBodyState.resolve(
            BotsBodyInput(
                phase: .failed("Bots did not answer."),
                hasSnapshot: true,
                machineCount: 1,
                onlineCount: 0,
                activeMachineName: "Studio",
                activeMachineOnline: false
            )
        ) else {
            return XCTFail("a failed load shows Try again")
        }
        XCTAssertEqual(failed.title, "Studio")
        XCTAssertEqual(failed.message, "Bots did not answer.")
        XCTAssertEqual(failed.recovery.label, "Try again")
        XCTAssertEqual(failed.symbolName, "bolt.horizontal.circle")

        guard case .roster(let unnamed?) = BotsBodyState.resolve(
            BotsBodyInput(phase: .failed("timed out"), hasSnapshot: true, machineCount: 1, onlineCount: 0)
        ) else {
            return XCTFail("a failed load without an active name uses GOAT Bot")
        }
        XCTAssertEqual(unnamed.title, "GOAT Bot")

        guard case .roster(let clear) = BotsBodyState.resolve(
            BotsBodyInput(
                phase: .loaded,
                hasSnapshot: true,
                machineCount: 1,
                onlineCount: 1,
                activeMachineName: "Studio",
                activeMachineOnline: true
            )
        ) else {
            return XCTFail("a healthy roster has no strip")
        }
        XCTAssertNil(clear)
    }

    @MainActor
    func testRecoveryDelayZeroShowsImmediatelyAndEightWaitsForTheScheduler() {
        let immediate = ManualBotsRecoveryScheduler()
        let now = BotsViewModel()
        now.armRecovery(delaySeconds: 0, using: immediate)
        XCTAssertEqual(immediate.delays, [0])
        XCTAssertTrue(now.recoveryVisible)

        let delayed = ManualBotsRecoveryScheduler()
        let later = BotsViewModel()
        later.armRecovery(delaySeconds: 8, using: delayed)
        XCTAssertEqual(delayed.delays, [8])
        XCTAssertFalse(later.recoveryVisible)
        delayed.fire()
        XCTAssertTrue(later.recoveryVisible)

        later.armRecovery(delaySeconds: nil, using: delayed)
        XCTAssertFalse(later.recoveryVisible)
    }

    func testNewBotGateOutcomes() {
        XCTAssertEqual(
            BotsNewBotGate.evaluate(BotsNewBotContext(loadingCatalog: true, hasMachine: false)),
            .ignore
        )
        XCTAssertEqual(
            BotsNewBotGate.evaluate(BotsNewBotContext(hasMachine: false)),
            .openAddEnvironment
        )
        XCTAssertEqual(
            BotsNewBotGate.evaluate(BotsNewBotContext(hasMachine: true, syncing: true, activeMachineID: "m", activeMachineOnline: true)),
            .alert(title: "New bot", message: "Syncing your bots and recent activity.")
        )
        XCTAssertEqual(
            BotsNewBotGate.evaluate(BotsNewBotContext(hasMachine: true)),
            .alert(title: "New bot", message: "Unavailable until a computer with GOAT Bot connects")
        )
        XCTAssertEqual(
            BotsNewBotGate.evaluate(
                BotsNewBotContext(
                    hasMachine: true,
                    activeMachineID: "m",
                    activeMachineName: "Studio",
                    activeMachineOnline: false
                )
            ),
            .alert(title: "New bot", message: "Unavailable while Studio is offline")
        )
        XCTAssertEqual(
            BotsNewBotGate.evaluate(
                BotsNewBotContext(hasMachine: true, activeMachineID: "m", activeMachineName: "Studio", activeMachineOnline: true)
            ),
            .present(machineID: "m")
        )
    }

    func testStatusLineStrings() {
        let attention = rosterStatusLine(
            bot("bot-main", activity: .needsAttention, unread: 3, machine: "Studio"),
            isMain: true
        )
        XCTAssertEqual(attention.subtitle, "Needs you · Studio")
        XCTAssertTrue(attention.needsYou)
        XCTAssertFalse(attention.working)

        let counted = rosterStatusLine(bot("m", needsYou: true, unread: 2, machine: "Studio"), isMain: false)
        // Unread messages are not owned asks (rosterStatus.ts:115-117): the waiting line, never a count.
        XCTAssertEqual(counted.subtitle, "Needs you · Studio")
        XCTAssertTrue(counted.needsYou)
        XCTAssertFalse(counted.working)

        let one = rosterStatusLine(bot("m", needsYou: true, unread: 1, machine: "Mini"), isMain: false)
        XCTAssertEqual(one.subtitle, "Needs you · Mini")

        let flagOnly = rosterStatusLine(bot("m", needsYou: true, unread: 0, machine: "Mini"), isMain: false)
        XCTAssertEqual(flagOnly.subtitle, "Needs you · Mini")

        let working = rosterStatusLine(bot("m", activity: .working, machine: "Mini"), isMain: false)
        XCTAssertEqual(working.subtitle, "Working · Mini")
        XCTAssertTrue(working.working)
        XCTAssertFalse(working.needsYou)

        let needsYouWins = rosterStatusLine(bot("m", activity: .working, needsYou: true, unread: 0, machine: "Mini"), isMain: false)
        XCTAssertEqual(needsYouWins.subtitle, "Needs you · Mini")
        XCTAssertFalse(needsYouWins.working)

        let main = rosterStatusLine(bot("bot-main", role: "Coordinator", machine: "Studio"), isMain: true)
        XCTAssertEqual(main.subtitle, "Main assistant")

        let purpose = rosterStatusLine(bot("m", role: "Reviews pull requests"), isMain: false)
        XCTAssertEqual(purpose.subtitle, "Reviews pull requests")

        let blank = rosterStatusLine(bot("m", role: "   "), isMain: false)
        XCTAssertEqual(blank.subtitle, "Member bot")
    }

    func testGeneratedBotNamesAndPostCreateRouting() {
        XCTAssertEqual(NewBotNaming.generatedName(taken: []), "New bot")
        XCTAssertEqual(NewBotNaming.generatedName(taken: ["New bot"]), "New bot 2")
        XCTAssertEqual(NewBotNaming.generatedName(taken: ["New bot", "New bot 2", "Other"]), "New bot 3")

        XCTAssertEqual(
            NewBotCreateRouting.open(
                tabMounted: true,
                activeMachineID: "m",
                openedOnMachineID: "m",
                resultMachineID: "m",
                botID: "bot-new",
                sessionThreadID: "thr"
            ),
            .goatBot("bot-new")
        )
        XCTAssertEqual(
            NewBotCreateRouting.open(
                tabMounted: true,
                activeMachineID: "m",
                openedOnMachineID: "m",
                resultMachineID: "other",
                botID: "bot-new",
                sessionThreadID: "thr-2"
            ),
            .thread(threadID: "thr-2", machineID: "other")
        )
        XCTAssertEqual(
            NewBotCreateRouting.open(
                tabMounted: false,
                activeMachineID: "m",
                openedOnMachineID: "m",
                resultMachineID: "m",
                botID: "bot-new",
                sessionThreadID: nil
            ),
            .none
        )
        XCTAssertEqual(
            NewBotCreateRouting.open(
                tabMounted: true,
                activeMachineID: "moved",
                openedOnMachineID: "m",
                resultMachineID: "other",
                botID: "bot-new",
                sessionThreadID: "thr-2"
            ),
            .none
        )
    }

    func testBotsSourcesOmitFabricatedAffordances() throws {
        let directory = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Bots/Tab", isDirectory: true)
        let files = try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "swift" }
        XCTAssertFalse(files.isEmpty)
        let banned = [".contextMenu", ".refreshable", "Message Bot", "Pin to top", "Open conversation"]
        for file in files {
            let text = try String(contentsOf: file, encoding: .utf8)
            for token in banned {
                XCTAssertFalse(text.contains(token), "\(file.lastPathComponent) contains \(token)")
            }
        }
    }

    private func roster(memberCount: Int) -> [BotRosterEntry] {
        [BotRosterEntry(id: "main", kind: .main)] + (1...memberCount).map {
            BotRosterEntry(id: "b\($0)", kind: .member)
        }
    }

    private func memberBots(_ count: Int) -> [BotRosterItem] {
        [bot("main")] + (1...count).map { bot("b\($0)") }
    }

    private func bot(
        _ id: String,
        activity: BotActivityState = .idle,
        needsYou: Bool = false,
        unread: Int = 0,
        role: String = "",
        machine: String = "Studio"
    ) -> BotRosterItem {
        BotRosterItem(
            id: id,
            name: id,
            roleSummary: role,
            machineID: machine,
            activityState: activity,
            needsYou: needsYou,
            unreadCount: unread,
            activeThreadID: nil
        )
    }

    private func isolatedDefaults() -> UserDefaults {
        let name = "goat.bots.pins.\(UUID().uuidString)"
        suiteName = name
        let defaults = UserDefaults(suiteName: name)
        defaults?.removePersistentDomain(forName: name)
        return defaults ?? .standard
    }

    private func isolatedStore() -> UserDefaultsBotPinStore {
        UserDefaultsBotPinStore(defaults: isolatedDefaults())
    }
}

/// The status line at a fixed minute, with machines named after their ids.
func rosterStatusLine(_ bot: BotRosterItem, isMain: Bool) -> BotStatusLine {
    let machines = ["Studio", "Mini"].map {
        MachineSummary(id: $0, name: $0, transportLabel: "LAN", status: .online, activeThreadCount: 0)
    }
    return BotStatusLine.resolve(bot, isMain: isMain, now: Date(timeIntervalSince1970: 0), machines: machines)
}
