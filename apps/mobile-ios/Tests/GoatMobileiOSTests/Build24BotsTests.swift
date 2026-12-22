import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 24, lane 1: tapping a bot's face, faces before the roster arrives, what a bot chat shows, sends and recovers.
@MainActor
final class Build24BotsTests: XCTestCase {
    static let marker = "[Capability: Browser; ref=capability_browser]"
    /// A message as the host stores it once `@Browser` was picked.
    static let stored = """
    Open \(marker) for me

    <goat_context version="1">
    <context kind="capability" id="capability_browser">
    Use the browser tools.
    </context>
    </goat_context>
    """

    // MARK: - No wrong face before the roster arrives

    func testARosterWithoutFacesKeepsTheFacesThisPhoneKnows() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "build24-\(UUID().uuidString)"))
        let cache = BotRosterDiskCache(defaults: defaults)
        let face = BotFaceDescriptor(shape: "drop", color: "#EC4899", isGoat: false, imageURL: "/api/bots/avatars/av_1.png")
        cache.save(bots: [bot(face: face)], scopeKey: "env-1")
        cache.save(bots: [bot(face: nil)], scopeKey: "env-1")
        let machine = MachineSummary(id: "env-1", name: "Studio", transportLabel: "", status: .offline, activeThreadCount: 0)
        XCTAssertEqual(cache.loadOfflineBots(scopeKey: "env-1", machines: [machine]).map(\.face), [face])
    }

    // MARK: - A waiting photo stays with its own chat (E2E-20)

    func testAWaitingPhotoIsNotReplacedByAnotherBotsPhoto() async throws {
        let folder = temporaryFolder(), staging = temporaryFolder()
        defer { [folder, staging].forEach { try? FileManager.default.removeItem(at: $0) } }
        let calls = Build23BotCalls(), outbox = GoatBotOutbox(folder: folder)
        let first = model(calls, chatID: "chat-a", isConnected: false, outbox: outbox, staging: staging)
        let second = model(calls, chatID: "chat-b", isConnected: false, outbox: outbox, staging: staging)
        first.stageData(Data("photo A".utf8), fileName: "photo.jpg", mimeType: "image/jpeg", failureTitle: "")
        first.composerText = "from A"
        first.send()
        second.stageData(Data("photo B".utf8), fileName: "photo.jpg", mimeType: "image/jpeg", failureTitle: "")
        XCTAssertNotEqual(first.sentAttachmentsByKey.values.joined().map(\.id), second.attachments.map(\.id))

        first.bot = bot(chatID: "chat-a", isConnected: true)
        first.pumpOutbox()
        let sends = await firstSends(calls)
        XCTAssertEqual(sends.map(\.text), ["from A"])
        XCTAssertEqual(sends.first?.files, ["photo A"])
    }

    /// Clearing the other chat's draft deletes its staged copy, which must not be the waiting one.
    func testAWaitingPhotoOutlivesItsStagedCopy() async throws {
        let folder = temporaryFolder(), staging = temporaryFolder()
        defer { [folder, staging].forEach { try? FileManager.default.removeItem(at: $0) } }
        let calls = Build23BotCalls()
        let chat = model(calls, chatID: "chat-a", isConnected: false, outbox: GoatBotOutbox(folder: folder), staging: staging)
        chat.stageData(Data("photo A".utf8), fileName: "photo.jpg", mimeType: "image/jpeg", failureTitle: "")
        chat.composerText = "from A"
        chat.send()
        try FileManager.default.removeItem(at: staging)
        chat.bot = bot(chatID: "chat-a", isConnected: true)
        chat.pumpOutbox()
        let sends = await firstSends(calls)
        XCTAssertEqual(sends.first?.files, ["photo A"], "The outbox sends the copy it keeps")
    }

    // MARK: - Calls through the shipping app's wrappers

    /// The app hands every screen a gated client around a deferred one around the live one.
    private func shippingClient(_ bridge: FakeNativeClientBridge) async throws -> (client: any GoatCoreClientProtocol, bootstrap: GoatAppBootstrap, folder: URL) {
        let folder = temporaryFolder(), keychain = InMemoryKeychainForRealHub(), identity = GoatAppIdentity.dev
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        NativePairedMachineStore(backend: keychain, accessGroup: identity.keychainAccessGroup).savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-1", nodeID: "node-1", displayName: "Studio", remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: ["https://relay.goat.invalid"], direct: [], hostAddress: "", routeKindRaw: "pen_relay"
            ),
        ])
        let bootstrap = GoatAppBootstrap(
            identity: identity, protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoopBackgroundTaskRunner(), keychainBackend: keychain, cacheDirectoryOverride: folder, bridgeFactory: { _, _, _ in bridge }
        )
        _ = await bootstrap.cutoverGate.awaitMigration(waitForUnlock: false)
        return (bootstrap.coreClient, bootstrap, folder)
    }

    func testCancelAndSyncingReachTheLiveClientThroughBothWrappers() async throws {
        let (client, bootstrap, folder) = try await shippingClient(FakeNativeClientBridge())
        defer { try? FileManager.default.removeItem(at: folder) }
        let calls = try XCTUnwrap(client as? any GoatBotClientCalls)
        do {
            try await calls.goatBotCancelQueued(botID: "env-1::helper", chatID: "chat", inputID: " ")
            XCTFail("An empty id is refused")
        } catch {
            XCTAssertEqual(error.localizedDescription, GoatCoreError.rpcFailure(message: "Missing queued message ID.").localizedDescription)
        }
        let live = try XCTUnwrap(bootstrap.existingLiveClientIfInitialized() as? LiveGoatCoreClient)
        for status in [MachineConnectionStatus.connecting, .offline] {
            live.lock.withLock { live.connectionStatusByEnv["env-1"] = status }
            XCTAssertEqual(live.goatBotIsSyncing(machineID: "env-1"), status == .connecting)
            XCTAssertEqual(calls.goatBotIsSyncing(machineID: "env-1"), status == .connecting)
        }
    }

    // MARK: - The bot's status in every language (UX-06)

    func testTheStatusLineSpeaksEveryLanguage() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        func lines(_ language: String) -> [String] {
            [
                bot(activity: .working, startedAt: now.addingTimeInterval(-125 * 60)), bot(activity: .working), bot(asks: 1), bot(asks: 3),
                bot(), bot(machineID: "gone", activity: .needsAttention),
            ].map {
                BotStatusLine.resolve($0, isMain: false, now: now, machineNamesByID: ["env-1": "Studio"], locale: Locale(identifier: language)).subtitle
            } + [BotStatusLine.resolve(bot(), isMain: true, now: now, machineNamesByID: [:], locale: Locale(identifier: language)).subtitle]
        }
        let english = lines("en")
        XCTAssertEqual(english, [
            "Working 2h 5m · Studio", "Working · Studio", "1 item needs you", "3 items need you", "Member bot", "Needs you · Paired machine",
            "Main assistant",
        ])
        for language in GoatSupportedLocale.allCases where language != .en {
            for (line, original) in zip(lines(language.rawValue), english) {
                XCTAssertNotEqual(line, original, language.rawValue)
            }
        }
    }

    // MARK: - Fixtures

    private func firstSends(_ calls: Build23BotCalls) async -> [Build23BotCalls.Send] {
        let deadline = ContinuousClock.now.advanced(by: .seconds(3))
        while await calls.sends.isEmpty, ContinuousClock.now < deadline { try? await Task.sleep(for: .milliseconds(2)) }
        return await calls.sends
    }

    func bot(
        machineID: String = "env-1", activity: BotActivityState = .idle, startedAt: Date? = nil, asks: Int = 0, face: BotFaceDescriptor? = nil
    ) -> BotRosterItem {
        BotRosterItem(
            id: "helper", name: "Helper", roleSummary: "", machineID: machineID, activityState: activity, needsYou: false, unreadCount: 0,
            activeThreadID: "chat", isOwnedAgent: true, ownedAskCount: asks, workingStartedAt: startedAt, latestAnswerExcerpt: nil, face: face
        )
    }

    func bot(chatID: String, isConnected: Bool) -> GoatBotFullBot {
        GoatBotFullBot(
            id: "env-1::\(chatID)-bot", name: "Helper", machineName: "Studio", machineID: "env-1", isConnected: isConnected,
            chats: [GoatBotChat(id: chatID, title: "Helper")], isMain: false
        )
    }

    func model(
        _ calls: any GoatBotClientCalls, chatID: String = "chat", isConnected: Bool = true, outbox: GoatBotOutbox? = nil, staging: URL? = nil
    ) -> GoatBotFullViewModel {
        let model = GoatBotFullViewModel(service: ClientGoatBotFullService(calls: calls), attachmentStagingDirectory: staging ?? temporaryFolder())
        if let outbox { model.outbox = outbox }
        model.bot = bot(chatID: chatID, isConnected: isConnected)
        model.chats = model.bot?.chats ?? []
        model.chatID = chatID
        return model
    }

    func temporaryFolder() -> URL { URL.temporaryDirectory.appendingPathComponent("build24-\(UUID().uuidString)") }
}

private final class NoopBackgroundTaskRunner: SuspensionBackgroundTaskRunner, @unchecked Sendable {
    func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? { 1 }
    func end(_ taskID: Int) {}
}
