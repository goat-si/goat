#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Build 31: older bot messages come in above the reader, who stays at the message they read. Needs a simulator.
extension Build30StreamingFeedTests {
    /// The chat of a computer whose older pages arrive when the test lets them.
    private func pagedChat(turns: Int = 45) async throws -> (model: GoatBotFullViewModel, calls: Build31PagedCalls) {
        let host = Build31BotHost()
        host.addTurns(1...turns, tools: 3)
        let calls = Build31PagedCalls(client: try await host.connect(), host: host)
        let model = Build31BotHost.model(calls)
        await model.loadChat(generation: model.generation)
        _ = try await watch(GoatBotChatView(viewModel: model))
        try await wait("the rest of the short first page") { host.reads.count >= 2 && model.rows.count > 20 }
        try await settle(0.3)
        XCTAssertTrue(model.hasOlderHistory)
        return (model, calls)
    }

    private func wait(_ what: String, until condition: () async throws -> Bool) async throws {
        for _ in 0..<200 { if try await condition() { return }; try await settle(0.05) }
        XCTFail("timed out: \(what)")
    }

    private func top(of id: String) throws -> CGFloat? { try Self.mounted(in: XCTUnwrap(feed))[id]?.minY }

    /// The day above the first message belongs to another one once older messages of that day are there.
    private func topMessage() throws -> (id: String, top: CGFloat) {
        let rows = try Self.mounted(in: XCTUnwrap(feed)).filter { $0.value.maxY > 0 && !$0.key.hasPrefix("day:") }
        let row = try XCTUnwrap(rows.min { $0.value.minY < $1.value.minY })
        return (row.key, row.value.minY)
    }

    /// A tap on the row at the top asks for the page as a scroll to it does. A row in the chat cannot be pressed from here.
    func testTheRowAtTheTopIsLargeEnoughToTap() async throws {
        for error in [nil, "failed"] {
            let model = Build31BotHost.model(Build31SyncCalls())
            (model.hasMoreHistory, model.oldestSeq, model.olderHistoryError) = (true, 9, error)
            var taps = 0
            let screen = Build23Screen(GoatBotOlderHistoryHeaderView(viewModel: model) { taps += 1 })
            try await settle(0.3)
            let english = Locale(identifier: "en")
            let label = error == nil ? BotL10n.loadEarlierMessages(english) : BotL10n.earlierMessagesFailed(english)
            let button = try XCTUnwrap(screen.elements.first { $0.accessibilityLabel == label })
            XCTAssertGreaterThanOrEqual(button.accessibilityFrame.height, 44)
            XCTAssertTrue(button.accessibilityActivate())
            XCTAssertEqual(taps, 1)
            screen.close()
        }
    }

    /// By a scroll and under a finger, page after page.
    func testOlderBotMessagesLeaveTheReaderWhereTheyAre() async throws {
        for way in ["scroll", "finger"] {
            let (model, calls) = try await pagedChat()
            try await scrollUp(by: XCTUnwrap(feed).contentOffset.y + XCTUnwrap(feed).adjustedContentInset.top)
            let feed = try XCTUnwrap(feed)
            for page in 1...2 {
                if way == "finger" { feed.delegate?.scrollViewWillBeginDragging?(feed) }
                feed.contentOffset.y = -feed.adjustedContentInset.top
                try await wait("\(way): page \(page) is asked for") {
                    if feed.contentOffset.y > 60 - feed.adjustedContentInset.top { feed.contentOffset.y = -feed.adjustedContentInset.top }
                    return await calls.waiting == 1
                }
                try await settle(0.1)
                let count = model.rows.count, before = try topMessage()
                await calls.release()
                try await wait("\(way): page \(page) arrives") { model.rows.count > count }
                try await settle(0.4)
                let now = try XCTUnwrap(top(of: before.id), "\(way), page \(page): \(before.id) left the screen")
                XCTAssertEqual(now, before.top, accuracy: 2, "\(way), page \(page): \(before.id) moved")
                if way == "finger" { feed.delegate?.scrollViewDidEndDragging?(feed, willDecelerate: false) }
                try await settle(0.5)
            }
            model.cancelAllTasks()
            screen?.close()
        }
    }

    /// The reader goes on and on, without a tap, up to the first message.
    func testScrollingReachesTheFirstBotMessage() async throws {
        let (model, calls) = try await pagedChat(turns: 60)
        await calls.open()
        try await scrollUp(by: XCTUnwrap(feed).contentOffset.y)
        let feed = try XCTUnwrap(feed)
        for _ in 0..<120 where model.hasOlderHistory {
            feed.contentOffset.y = max(-feed.adjustedContentInset.top, feed.contentOffset.y - 1_500)
            try await settle(0.1)
        }
        XCTAssertFalse(model.hasOlderHistory)
        XCTAssertEqual(model.rows.count, 120)
        XCTAssertEqual(model.rows.first?.text, "Q1")
        model.cancelAllTasks()
    }

    // MARK: - The composers

    /// With one line and with several, the button of the model picker is the provider's mark, and VoiceOver reads the rest.
    func testTheModelButtonOfEveryComposerIsOnlyAMark() async throws {
        let bot = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        let models = [
            ComposerModelOption(id: "neon", displayName: "Gemini Neon", providerLabel: "Antigravity", providerInstanceID: "antigravity-2", isUnavailable: false,
                                providerDriver: "antigravity", providerAccentColor: "#DB2777", providerAccountLabel: "w•••@x.io"),
        ]
        bot.activeModelState = GoatBotModelState(
            providerID: "antigravity-2",
            configuration: ComposerConfiguration(modelID: "neon", modelLabel: "Gemini Neon", providerInstanceID: "antigravity-2", effort: .high),
            availableModels: models, canChange: true
        )
        let thread = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: PreviewGoatCoreClient())
        await thread.load()
        thread.composerConfig = ComposerConfiguration(modelID: "neon", modelLabel: "Gemini Neon", providerInstanceID: "antigravity-2", effort: .high)
        for text in ["", "one\ntwo\nthree"] {
            bot.composerText = text
            thread.draftText = text
            for (name, view) in [("bot", AnyView(GoatBotComposerBar(viewModel: bot, staticLayout: false))), ("thread", AnyView(ThreadComposerBarView(viewModel: thread) {}))] {
                let screen = Build23Screen(view)
                try await settle(0.5)
                let button = try XCTUnwrap(screen.elements.first { $0.accessibilityLabel?.contains("Gemini Neon") == true }, "\(name) \(text.count)")
                XCTAssertLessThanOrEqual(button.accessibilityFrame.width, 60, "\(name) \(text.count): \(button.accessibilityLabel ?? "")")
                XCTAssertGreaterThanOrEqual(button.accessibilityFrame.height, 44)
                XCTAssertGreaterThanOrEqual(button.accessibilityFrame.width, 44)
                let label = button.accessibilityLabel ?? ""
                XCTAssertTrue(label.lowercased().contains("antigravity") && label.lowercased().contains("high"), label)
                screen.close()
            }
        }
        bot.cancelAllTasks()
    }
}

/// A computer's chat whose older pages wait for the test.
actor Build31PagedCalls: GoatBotClientCalls {
    private nonisolated let client: LiveGoatCoreClient
    private var gates: [CheckedContinuation<Void, Never>] = []
    private var isOpen = false
    var waiting: Int { gates.count }

    /// Kept, because the client only knows its connection.
    private nonisolated let host: Build31BotHost

    init(client: LiveGoatCoreClient, host: Build31BotHost) {
        self.client = client
        self.host = host
    }

    func open() {
        isOpen = true
        release()
    }

    func release() {
        gates.forEach { $0.resume() }
        gates = []
    }

    func goatBotLoadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot { try await client.goatBotLoadChat(botID: botID, chatID: chatID) }
    func goatBotLoadOlderChat(botID: String, chatID: String, before: UInt64, limit: Int) async throws -> GoatBotChatSnapshot {
        if !isOpen { await withCheckedContinuation { gates.append($0) } }
        return try await client.goatBotLoadOlderChat(botID: botID, chatID: chatID, before: before, limit: limit)
    }
    nonisolated func goatBotChatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
        client.goatBotChatEvents(botID: botID, chatID: chatID)
    }
    func goatBotCancelQueued(botID: String, chatID: String, inputID: String) async throws {}
}
#endif
