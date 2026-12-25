#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Build 34: a lost connection and unsent messages as a person sees them, read from the screen the way VoiceOver does it. These tests use
/// nothing that Build 33 did not have, so they also run on it.
@MainActor
final class Build34ReconnectScreenTests: XCTestCase {
    private static let offline = GoatCoreError.environmentOffline(environmentID: "mac-studio")

    private func labels(_ screen: Build23Screen) -> [String] { screen.elements.compactMap(\.accessibilityLabel) }

    private func rest(_ seconds: TimeInterval) async throws {
        // discipline-allow: test-fixed-sleep real display delays; no child process or deadline
        try await Task.sleep(for: .seconds(seconds))
    }

    private func loaded(_ service: ScriptedGoatBotService = ScriptedGoatBotService()) async -> GoatBotFullViewModel {
        let model = await GoatBotFullTestHarness.loaded(service)
        model.briefing = nil
        model.approvals = []
        return model
    }

    private func bubble(_ delivery: GoatBotDelivery, id: String = "local-1", createdAt: Date, online: Bool = true) async -> Build23Screen {
        let model = await loaded()
        model.bot?.isConnected = online
        let row = GoatBotChatRow(id: id, kind: .user, text: "Ship it", createdAt: createdAt, delivery: delivery)
        return Build23Screen(GoatBotUserBubbleView(row: row, position: .single, maxWidth: 320, viewModel: model))
    }

    // MARK: - Bot chat

    func testAChatThatCannotOpenSaysWhyAndOffersRetry() async throws {
        let service = ScriptedGoatBotService()
        await service.setError("loadChat", Self.offline)
        let model = await GoatBotFullTestHarness.loaded(service)
        let screen = Build23Screen(GoatBotChatView(viewModel: model))
        defer { screen.close(); model.cancelAllTasks() }
        await screen.settle { labels(screen).contains { $0.contains("Couldn't load messages") } }
        XCTAssertTrue(labels(screen).contains { $0.contains("Couldn't load messages") }, "\(labels(screen))")
        XCTAssertTrue(labels(screen).contains("Retry loading messages"), "\(labels(screen))")
    }

    func testAChatThatLoadsShowsTheShapeOfAConversation() async throws {
        let service = ScriptedGoatBotService()
        await service.hold("loadChat:chat-main")
        let model = GoatBotFullViewModel(service: service, clock: GoatBotFullFixtures.clock)
        let screen = Build23Screen(GoatBotChatView(viewModel: model))
        defer { screen.close(); model.cancelAllTasks() }
        await service.arrived("loadChat")
        await screen.settle { labels(screen).contains { $0.hasPrefix("Loading messages") } }
        XCTAssertTrue(labels(screen).contains { $0.hasPrefix("Loading messages") }, "\(labels(screen))")
        await service.release("loadChat:chat-main")
    }

    /// The messages stay, nothing shows at first, and then one calm line does.
    func testALostConnectionIsNamedOnceAndAfterAMoment() async throws {
        let service = ScriptedGoatBotService()
        let model = await loaded(service)
        model.recovery.delay = { _ in .seconds(600) }
        let screen = Build23Screen(GoatBotChatView(viewModel: model))
        defer { screen.close(); model.cancelAllTasks() }
        try await rest(0.5)
        await service.setError("loadChat", Self.offline)
        await model.loadChat(generation: model.generation)
        try await rest(0.3)
        let raw = Self.offline.localizedDescription
        XCTAssertFalse(labels(screen).contains { $0.contains("Reconnecting to") || $0 == raw }, "too early: \(labels(screen))")
        await screen.settle { labels(screen).contains { $0.contains("Reconnecting to mac-studio") } }
        XCTAssertEqual(labels(screen).filter { $0.contains("Reconnecting to mac-studio") }.count, 1, "\(labels(screen))")
        XCTAssertTrue(labels(screen).contains("Try to reconnect now"))
        XCTAssertFalse(labels(screen).contains(raw), "the strip says it already")
        XCTAssertFalse(model.rows.isEmpty)
    }

    /// A message that waits becomes the last row again when a reconnect sorts the rows. The reader stays where they read.
    func testAReconnectLeavesTheReaderWhereTheyRead() async throws {
        let model = await Build32BotChatScreen.conversation(12)
        let chat = try await Build32BotChatScreen(model)
        defer { chat.close() }
        let sent = GoatBotChatRow(
            id: "local-1", kind: .user, text: "And then?", createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(80_000),
            delivery: .waitingForConnection
        )
        let earlier = model.rows
        model.replaceRows(earlier + [sent])
        try await chat.settle(0.6)
        XCTAssertLessThan(chat.distanceFromEnd, 4, "a message just sent shows")

        _ = try await chat.drag(by: -60, times: 30)
        try await chat.settle(0.4)
        let place = try chat.topRow(), distance = chat.distanceFromEnd
        XCTAssertGreaterThan(distance, 400)
        let reply = GoatBotChatRow(
            id: "reply", kind: .bot, text: "Done.", createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(81_000)
        )
        model.replaceRows(earlier + [sent, reply])
        try await chat.settle(0.3)
        model.replaceRows(earlier + [reply, sent])
        try await chat.settle(0.6)
        XCTAssertGreaterThan(chat.distanceFromEnd, 400, "the reconnect took the reader to the end")
        XCTAssertEqual(try chat.topRow().id, place.id)
        XCTAssertEqual(try chat.topRow().top, place.top, accuracy: 2)
    }

    // MARK: - Unsent messages of a bot chat

    func testAMessageJustSentSaysNothingAboutItsDelivery() async throws {
        let screen = await bubble(.sending, createdAt: Date())
        defer { screen.close() }
        try await rest(0.3)
        XCTAssertFalse(labels(screen).contains { $0.hasPrefix("Sending") }, "\(labels(screen))")
        await screen.settle { labels(screen).contains { $0.hasPrefix("Sending") } }
        XCTAssertTrue(labels(screen).contains { $0.hasPrefix("Sending") }, "it takes longer than usual: \(labels(screen))")
    }

    func testAMessageNamesTheComputerItWaitsFor() async throws {
        let screen = await bubble(.waitingForConnection, createdAt: Date(timeIntervalSinceNow: -60), online: false)
        defer { screen.close() }
        await screen.settle { labels(screen).contains("Will send when mac-studio reconnects") }
        XCTAssertTrue(labels(screen).contains("Will send when mac-studio reconnects"), "\(labels(screen))")
        XCTAssertFalse(labels(screen).contains("Retry"))
    }

    func testAMessageNobodyConfirmedIsNotCalledFailed() async throws {
        let screen = await bubble(.failed(rejection: nil, reason: .unknownDelivery), createdAt: Date(timeIntervalSinceNow: -60))
        defer { screen.close() }
        await screen.settle { labels(screen).contains("Not confirmed") }
        XCTAssertTrue(labels(screen).contains("Not confirmed"), "\(labels(screen))")
        XCTAssertFalse(labels(screen).contains("Not Delivered"))
        XCTAssertTrue(labels(screen).contains("Resend"))
        XCTAssertTrue(labels(screen).contains("Edit"))
    }

    func testAFailedMessageOffersRetryAndEdit() async throws {
        let screen = await bubble(.failed(rejection: nil, reason: .provider), createdAt: Date(timeIntervalSinceNow: -60))
        defer { screen.close() }
        await screen.settle { labels(screen).contains("Not Delivered") }
        XCTAssertTrue(Set(labels(screen)).isSuperset(of: ["Not Delivered", "Retry", "Edit"]), "\(labels(screen))")
    }

    // MARK: - Threads

    func testAFailedThreadMessageOffersRetryAndEdit() async throws {
        let entry = OutboxMessageEntry(
            id: "outbox-1", threadID: "t", text: "Hi", createdAt: Date(timeIntervalSinceNow: -60), status: .failed("The host refused it.")
        )
        let screen = Build23Screen(QueuedMessageWaitReasonView(entry: entry, onRetry: {}).environment(\.threadMessageEditQueuedAction, {}))
        defer { screen.close() }
        await screen.settle { labels(screen).contains("Not Delivered") }
        XCTAssertTrue(Set(labels(screen)).isSuperset(of: ["Not Delivered", "The host refused it.", "Retry", "Edit"]), "\(labels(screen))")
    }

    func testAnUnconfirmedThreadMessageSaysSo() async throws {
        let entry = OutboxMessageEntry(
            id: "outbox-1", threadID: "t", text: "Hi", createdAt: Date(timeIntervalSinceNow: -60), waitReason: .deliveryUncertain
        )
        let screen = Build23Screen(QueuedMessageWaitReasonView(entry: entry, onRetry: {}))
        defer { screen.close() }
        await screen.settle { labels(screen).contains("Not confirmed") }
        XCTAssertTrue(Set(labels(screen)).isSuperset(of: ["Not confirmed", "Resend"]), "\(labels(screen))")
    }

    /// The thread keeps its saved messages, and the strip names what the phone does about the connection.
    func testAThreadThatLostItsComputerSaysThatItReconnects() async throws {
        let host = try await SlowNetHost(connected: false)
        host.bridge.savePage("thr-1", LiveGoatCoreClient.stamped(SlowNetHost.page([
            SlowNetHost.message(1, "Hello", user: true), SlowNetHost.message(2, "Hi"),
        ]), at: Date().addingTimeInterval(-300)))
        let thread = host.screen()
        let screen = Build23Screen(NavigationStack { ThreadDetailView(viewModel: thread) })
        defer { screen.close() }
        await thread.load()
        thread.opening.now = { Date().addingTimeInterval(6) }
        thread.syncSocketStatus()
        await screen.settle { labels(screen).contains { $0.hasPrefix("Reconnecting to") } }
        XCTAssertTrue(labels(screen).contains { $0.hasPrefix("Reconnecting to") }, "\(labels(screen))")
        XCTAssertTrue(labels(screen).contains("Try to reconnect now"), "\(labels(screen))")
    }
}
#endif
