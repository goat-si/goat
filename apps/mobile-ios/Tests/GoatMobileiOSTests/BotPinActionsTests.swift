import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Pinning a bot from the list and from its own page.
@MainActor
final class BotPinActionsTests: XCTestCase {
    private let en = Locale(identifier: "en")

    private func bot(_ id: String, name: String? = nil, isMain: Bool = false, unread: Int = 0) -> BotRosterItem {
        var item = BotRosterItem(
            id: id, name: name ?? id, roleSummary: "", machineID: "mac", activityState: .idle, needsYou: false,
            unreadCount: unread, activeThreadID: nil
        )
        item.isMain = isMain
        return item
    }

    private func roster(_ members: Int) -> [BotRosterItem] {
        [bot("goat", name: "GOAT", isMain: true)] + (0..<members).map { bot("b\($0)", name: "Bot \($0)") }
    }

    private func defaults() -> UserDefaults {
        let name = "bot-pin-" + UUID().uuidString
        addTeardownBlock { UserDefaults().removePersistentDomain(forName: name) }
        return UserDefaults(suiteName: name)!
    }

    private func workspace(_ bots: [BotRosterItem], defaults: UserDefaults) async -> WorkspaceViewModel {
        let base = PreviewGoatCoreFixtures.sampleSnapshot
        let machine = MachineSummary(id: "mac", name: "Mac", transportLabel: "", status: .online, activeThreadCount: 0)
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(snapshot: WorkspaceSnapshot(
            accountInitials: "G", activeMachine: machine, machines: [machine], bots: bots, threads: [], inboxItems: [],
            librarySections: base.librarySections
        )), identity: .preview)
        workspace.botsTabModel = BotsViewModel(
            pinStore: UserDefaultsBotPinStore(defaults: defaults), hiddenStore: UserDefaultsBotHiddenStore(defaults: defaults),
            computerID: "mac"
        )
        await workspace.refresh()
        return workspace
    }

    private func chatBot(_ item: BotRosterItem, isMain: Bool = false) -> GoatBotFullBot {
        GoatBotFullBot(
            id: item.id, name: item.name, machineName: "Mac", machineID: item.machineID, isConnected: true, chats: [],
            chatTabsSupported: false, isMain: isMain
        )
    }

    // MARK: - What a bot offers

    func testTheMainBotOffersNothing() {
        let goat = BotRosterEntry(id: "goat", kind: .main)
        for pinned in [true, false] {
            XCTAssertTrue(BotRowActions.resolve(goat, pinned: pinned, canPinMore: true, canHide: true).isEmpty)
        }
    }

    func testAMemberOffersTheOppositeOfWhereItIsAndHide() {
        let member = BotRosterEntry(id: "b", kind: .member)
        XCTAssertEqual(BotRowActions.resolve(member, pinned: true, canPinMore: false, canHide: true), .init(pin: .unpin, canHide: true))
        XCTAssertEqual(BotRowActions.resolve(member, pinned: false, canPinMore: true, canHide: true), .init(pin: .pin, canHide: true))
        XCTAssertEqual(BotRowActions.resolve(member, pinned: false, canPinMore: false, canHide: true), .init(pin: nil, canHide: true))
    }

    func testTheLabelsFollowTheLanguage() {
        let ko = Locale(identifier: "ko")
        XCTAssertEqual(BotRowActions.Pin.pin.label(ko), "고정")
        XCTAssertEqual(BotRowActions.Pin.unpin.label(ko), "고정 해제")
    }

    // MARK: - The strip

    /// On an iPhone (seen on iOS 27.3) every contextMenu in one row of a List opened the same menu, so a long press on GOAT
    /// could unpin another bot. Only a device shows it (the host of these tests is a Mac), so this keeps the modifier off the faces.
    func testTheFacesShareNoContextMenu() throws {
        let tab = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Bots/Tab")
        func source(_ file: String) throws -> String { try String(contentsOf: tab.appendingPathComponent(file), encoding: .utf8) }
        let strip = try source("PinnedBotsStrip.swift")
        XCTAssertFalse(strip.contains(".contextMenu") || strip.contains(".botRowActions("))
        XCTAssertTrue(strip.contains("BotFaceButton("))
        let actions = try source("BotPinActions.swift")
        let start = try XCTUnwrap(actions.range(of: "struct BotFaceButton")), end = try XCTUnwrap(actions.range(of: "\nextension View {"))
        let face = actions[start.lowerBound..<end.lowerBound]
        XCTAssertFalse(face.contains(".contextMenu"))
        XCTAssertTrue(face.contains("primaryAction:"))
    }

    func testPinnedBotsFillBalancedRows() {
        XCTAssertEqual((0...6).map { PinnedBotsLayout.rowCounts($0, perRow: 3) }, [[], [1], [2], [3], [2, 2], [3, 2], [3, 3]])
        XCTAssertEqual(PinnedBotsLayout.rowCounts(5, perRow: 2), [2, 2, 1], "Very large text")
    }

    // MARK: - The switch on the bot's own page

    func testTheSwitchChangesThePinsOfTheList() async {
        let bots = roster(5), saved = defaults()
        let workspace = await workspace(bots, defaults: saved)
        let model = workspace.botsTabModel, last = chatBot(bots[5])
        XCTAssertEqual(model.pinSwitch(for: last, in: workspace), BotPinSwitch(isPinned: false))
        model.setPinned(true, bot: last, in: workspace)
        XCTAssertEqual(model.pinSwitch(for: last, in: workspace), BotPinSwitch(isPinned: true))
        XCTAssertTrue(model.sections(for: bots).pinned.contains { $0.id == "b4" })
        XCTAssertEqual(UserDefaultsBotPinStore(defaults: saved).pinnedIDs(for: "mac")?.contains("b4"), true, "It is saved")
        model.setPinned(false, bot: last, in: workspace)
        XCTAssertFalse(model.sections(for: bots).pinned.contains { $0.id == "b4" })
    }

    func testTheSwitchFindsABotByItsScopedID() async {
        let bots = roster(5)
        let workspace = await workspace(bots, defaults: defaults())
        let scoped = GoatBotFullBot(
            id: HostScopedThreadID.format(environmentID: "mac", threadID: "b4"), name: "Bot 4", machineName: "Mac",
            machineID: "mac", isConnected: true, chats: [], chatTabsSupported: false, isMain: false
        )
        XCTAssertNotNil(workspace.botsTabModel.pinSwitch(for: scoped, in: workspace))
    }

    func testABotAHubAnswersForKeepsItsSwitch() async {
        let bots = roster(5)
        let workspace = await workspace(bots, defaults: defaults())
        let elsewhere = GoatBotFullBot(
            id: "b4", name: "Bot 4", machineName: "Hub", machineID: "hub", isConnected: true, chats: [], chatTabsSupported: false, isMain: false,
            isHubHosted: true
        )
        XCTAssertNotNil(workspace.botsTabModel.pinSwitch(for: elsewhere, in: workspace))
        let stranger = GoatBotFullBot(
            id: "b4", name: "Bot 4", machineName: "Other", machineID: "other", isConnected: true, chats: [], chatTabsSupported: false, isMain: false
        )
        XCTAssertNil(workspace.botsTabModel.pinSwitch(for: stranger, in: workspace), "Two computers can use the same id")
    }

    func testTheMainBotAndAHiddenBotHaveNoSwitch() async {
        let bots = roster(5)
        let workspace = await workspace(bots, defaults: defaults())
        let model = workspace.botsTabModel
        XCTAssertNil(model.pinSwitch(for: chatBot(bots[0], isMain: true), in: workspace))
        model.setPinned(false, bot: chatBot(bots[0], isMain: true), in: workspace)
        XCTAssertEqual(model.sections(for: bots).pinned.first?.id, "goat")
        model.hide(botID: "b4", in: bots)
        XCTAssertNil(model.pinSwitch(for: chatBot(bots[5]), in: workspace))
    }

    func testAFullStripKeepsTheSwitchAndSaysWhy() async {
        let bots = roster(7)
        let workspace = await workspace(bots, defaults: defaults())
        let model = workspace.botsTabModel
        for bot in bots[1...5] { model.setPinned(true, bot: chatBot(bot), in: workspace) }
        let full = model.pinSwitch(for: chatBot(bots[7]), in: workspace)
        XCTAssertEqual(full, BotPinSwitch(isPinned: false, fullAt: 6))
        XCTAssertEqual(full?.canChange, false)
        XCTAssertEqual(model.pinSwitch(for: chatBot(bots[1]), in: workspace)?.canChange, true, "A pinned bot can always leave")
        XCTAssertTrue(BotL10n.pinsFull(6, Locale(identifier: "ko")).contains("6"))
    }

    // MARK: - On screen

    #if os(macOS)
    private func face(_ unread: Int, _ locale: Locale) -> CGFloat {
        let bot = bot("b", name: "Helper", unread: unread)
        let status = BotStatusLine.resolve(bot, isMain: false, now: Date(), machineNamesByID: [:], locale: locale)
        let face = PinnedBotFace(bot: bot, status: status, showsStatus: false, onOpen: {}).frame(width: 112)
        return NSHostingView(rootView: face.environment(\.locale, locale)).fittingSize.height
    }

    func testAnUnreadMessageMovesNoFaceOrName() {
        for locale in [en, Locale(identifier: "ko")] { XCTAssertEqual(face(1, locale), face(0, locale), locale.identifier) }
    }

    private func tab(_ bots: [BotRosterItem]) async -> (WorkspaceViewModel, Build25Screen) {
        let workspace = await workspace(bots, defaults: defaults())
        return (workspace, Build25Screen(AnyView(BotsTabView(workspace: workspace)), size: CGSize(width: 390, height: 1200)).settled())
    }

    func testVoiceOverPinsAndHidesFromFacesAndRows() async {
        let bots = roster(5)
        let (workspace, screen) = await tab(bots)
        defer { screen.close() }
        XCTAssertEqual(screen.customActions("Open GOAT"), [], "GOAT always stays on top")
        XCTAssertEqual(screen.customActions("Open Bot 0").sorted(), ["Hide bot", "Unpin"])
        XCTAssertEqual(screen.customActions("Open Bot 4").sorted(), ["Hide bot", "Pin"])
        XCTAssertTrue(screen.runCustomAction("Pin", on: "Open Bot 4"))
        XCTAssertTrue(workspace.botsTabModel.sections(for: bots).pinned.contains { $0.id == "b4" })
        XCTAssertTrue(screen.runCustomAction("Unpin", on: "Open Bot 0"))
        XCTAssertFalse(workspace.botsTabModel.sections(for: bots).pinned.contains { $0.id == "b0" })
        XCTAssertTrue(screen.runCustomAction("Hide bot", on: "Open Bot 2"))
        XCTAssertTrue(workspace.botsTabModel.sections(for: bots).hidden.contains { $0.id == "b2" })
    }

    func testASwipeFromTheLeadingEdgePinsRowsOnly() async {
        let (_, screen) = await tab(roster(5))
        defer { screen.close() }
        // The faces, the heading, then the three bots of the list.
        XCTAssertEqual(screen.leadingSwipes, [[], [], ["Pin"], ["Pin"], ["Pin"]])
    }

    /// Without a swipe action iOS took the swipe for a tap and opened the chat (seen on iOS 27.3).
    func testAFullStripKeepsTheSwipeButPinsNothing() async {
        let bots = roster(7)
        let (workspace, screen) = await tab(bots)
        defer { screen.close() }
        for bot in bots[1...5] { workspace.botsTabModel.setPinned(true, bot: chatBot(bot), in: workspace) }
        _ = screen.settled()
        XCTAssertEqual(screen.leadingSwipes, [[], [], ["Pin (6/6)"], ["Pin (6/6)"]])
        XCTAssertEqual(screen.customActions("Open Bot 6"), ["Hide bot"])
        let model = workspace.botsTabModel, pinned = model.sections(for: bots).pinned.map(\.id)
        model.setPinned(true, bot: chatBot(bots[7]), in: workspace)
        XCTAssertEqual(model.sections(for: bots).pinned.map(\.id), pinned, "The core refuses a seventh pin")
    }

    func testTheSwipeCountsEveryPinnedBotDuringASearch() async {
        let bots = roster(7)
        let workspace = await workspace(bots, defaults: defaults())
        for bot in bots[1...5] { workspace.botsTabModel.setPinned(true, bot: chatBot(bot), in: workspace) }
        let all = BotsRosterProjection(
            botsByID: Dictionary(uniqueKeysWithValues: bots.map { ($0.id, $0) }), sections: workspace.botsTabModel.sections(for: bots),
            hasWorkingBot: false
        )
        let found = all.matching("Bot 6", machineNamesByID: [:], locale: en).sections
        XCTAssertEqual(found.unpinned.map(\.id), ["b6"])
        XCTAssertTrue(found.pinned.isEmpty)
        XCTAssertEqual(found.pinnedTotal, 6)
        XCTAssertEqual(BotRowActions.Pin.swipeLabel(fullAt: found.pinnedTotal, Locale(identifier: "ko")), "고정 (6/6)")
        XCTAssertEqual(BotRowActions.Pin.swipeLabel(fullAt: nil, en), "Pin")
    }

    func testTheListShowsNoPinButtons() async {
        let workspace = await workspace(roster(5), defaults: defaults())
        let screen = Build25Screen(AnyView(BotsTabView(workspace: workspace)), size: CGSize(width: 390, height: 852))
        defer { screen.close() }
        let shown = screen.labels
        XCTAssertTrue(shown.contains { $0.contains("Bot 0") } && shown.contains { $0.contains("Bot 4") }, "\(shown)")
        XCTAssertFalse(shown.contains { $0 == "Pin" || $0 == "Unpin" || $0.hasPrefix("Pin Bot") || $0.hasPrefix("Unpin Bot") }, "\(shown)")
    }
    #endif
}
