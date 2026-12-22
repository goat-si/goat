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

    /// After a restart the row shows the outbox's own copy, so a Retry that cannot be saved must leave that copy alone.
    func testARetryThatCannotBeSavedKeepsThePhoto() async throws {
        let folder = temporaryFolder(), staging = temporaryFolder(), files = FileManager.default
        defer {
            try? files.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
            [folder, staging].forEach { try? files.removeItem(at: $0) }
        }
        let before = model(Build23BotCalls(), isConnected: false, outbox: GoatBotOutbox(folder: folder), staging: staging)
        before.stageData(Data("photo".utf8), fileName: "photo.jpg", mimeType: "image/jpeg", failureTitle: "")
        before.composerText = "Look"
        before.send()
        try files.removeItem(at: staging)
        // The app was closed while the message went out.
        _ = try GoatBotOutboxFileBackend(folder: folder).apply(.beginNext(threadID: "chat"), environmentID: "env-1")

        let calls = Build23BotCalls()
        let after = model(calls, isConnected: false, outbox: GoatBotOutbox(folder: folder), staging: staging)
        after.restoreOutboxRows()
        let key = try XCTUnwrap(after.rows.last?.id)
        let kept = try XCTUnwrap(after.sentAttachmentsByKey[key]?.first.flatMap { URL(string: $0.localURI) })
        XCTAssertTrue(files.fileExists(atPath: kept.path))

        try files.setAttributes([.posixPermissions: 0o500], ofItemAtPath: folder.path)
        after.retry(rowID: key)
        XCTAssertTrue(files.fileExists(atPath: kept.path), "The only copy stays")
        XCTAssertNotNil(after.alert, "The person hears that it was not saved")
        XCTAssertEqual(after.rows.last?.delivery, .failed(rejection: nil, reason: .unknownDelivery), "It still offers Retry")

        try files.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
        after.bot = bot(chatID: "chat", isConnected: true)
        after.retry(rowID: key)
        let sends = await firstSends(calls)
        XCTAssertEqual(sends.first?.files, ["photo"])
    }

    /// What became of a message has already happened, so it counts even when it cannot be saved.
    func testAFailureThatCannotBeSavedStillOffersRetry() throws {
        let folder = temporaryFolder(), files = FileManager.default
        defer {
            try? files.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
            try? files.removeItem(at: folder)
        }
        let store = GoatBotOutboxFileBackend(folder: folder)
        _ = try store.apply(.submit(GoatBotOutboxRecord(
            clientKey: "local-1", text: "Hi", createdAt: "", bot: .init(environmentId: "env-1", threadId: "chat"), serviceBotID: "env-1::helper"
        )), environmentID: "env-1")
        _ = try store.apply(.beginNext(threadID: "chat"), environmentID: "env-1")
        try files.setAttributes([.posixPermissions: 0o500], ofItemAtPath: folder.path)
        _ = try? store.apply(.failed(clientKey: "local-1", failure: "connection"), environmentID: "env-1")
        XCTAssertEqual(try store.view(environmentID: "env-1").entries.map(\.state), [.failed])
        XCTAssertThrowsError(try store.apply(.discard(clientKey: "local-1"), environmentID: "env-1"), "A choice that is not saved did not happen")
    }

    // MARK: - Calls through the shipping app's wrappers

    /// The app hands every screen a gated client around a deferred one around the live one.
    private func shippingClient(
        _ bridge: FakeNativeClientBridge, keychain: Build24Keychain = Build24Keychain(), isLockedAtLaunch: Bool = false
    ) async throws -> (client: any GoatCoreClientProtocol, bootstrap: GoatAppBootstrap, folder: URL) {
        let folder = temporaryFolder(), identity = GoatAppIdentity.dev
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
        keychain.isLocked.value = isLockedAtLaunch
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

    /// The outbox drops what a removed computer left behind, but a list that could not be read yet names no removed computer.
    func testUnsentMessagesOutliveAnUnreadListOfComputersAndNotARemovedOne() async throws {
        let keychain = Build24Keychain()
        let (client, bootstrap, folder) = try await shippingClient(FakeNativeClientBridge(), keychain: keychain, isLockedAtLaunch: true)
        let kept = temporaryFolder(), defaults = try XCTUnwrap(UserDefaults(suiteName: "build24-(UUID().uuidString)"))
        defer { [folder, kept].forEach { try? FileManager.default.removeItem(at: $0) } }
        _ = try? await (client as? any GoatBotClientCalls)?.goatBotList()
        let live = try XCTUnwrap(bootstrap.existingLiveClientIfInitialized() as? LiveGoatCoreClient)
        XCTAssertTrue(live.hasPendingHydrationRetry)

        let outbox = GoatBotOutbox(folder: kept, defaults: defaults)
        outbox.keepOnly(paired: ["env-1", "env-removed"])
        for environmentID in ["env-1", "env-removed"] {
            try outbox.submit(GoatBotOutboxRecord(
                clientKey: "local-(environmentID)", text: "Later", createdAt: Date().ISO8601Format(),
                bot: .init(environmentId: environmentID, threadId: "chat"), serviceBotID: "(environmentID)::helper"
            ), attachments: [])
        }
        func waiting() -> [String] {
            ["env-1", "env-removed"].filter { !outbox.entries(environmentID: $0, chatID: "chat").isEmpty }
        }
        // A computer paired while the saved ones are still unknown.
        live.lock.withLock {
            live.pairedMachines["env-new"] = PersistedPairedMachineRecord(
                environmentID: "env-new", nodeID: "node-new", displayName: "New", remoteNoisePubB64: Data(repeating: 0x43, count: 32).base64EncodedString(),
                relays: ["https://relay.goat.invalid"], direct: [], hostAddress: "", routeKindRaw: "pen_relay"
            )
            live.machineOrder.append("env-new")
        }
        outbox.attach(client)
        XCTAssertEqual(waiting(), ["env-1", "env-removed"])

        keychain.isLocked.value = false
        live.retryMachineHydrationIfNeeded()
        XCTAssertFalse(live.hasPendingHydrationRetry)
        outbox.attach(client)
        XCTAssertEqual(waiting(), ["env-1"], "The list is read, and one computer is not on it")
    }

    func testAPhotoWithALongNameIsKept() {
        for name in [String(repeating: "a", count: 200) + ".jpg", String(repeating: "b", count: 251) + ".jpg", String(repeating: "c", count: 255)] {
            let folder = temporaryFolder(), staging = temporaryFolder()
            defer { [folder, staging].forEach { try? FileManager.default.removeItem(at: $0) } }
            let chat = model(Build23BotCalls(), isConnected: false, outbox: GoatBotOutbox(folder: folder), staging: staging)
            chat.stageData(Data("photo".utf8), fileName: name, mimeType: "image/jpeg", failureTitle: "")
            XCTAssertNil(chat.attachmentAlert)
            chat.composerText = "Look"
            chat.send()
            XCTAssertNil(chat.alert)
            XCTAssertEqual(chat.rows.first?.attachments.map(\.name), [name], "The person's own name still shows")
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

    func testTheChatAndItsHomeReadInEveryLanguage() {
        func words(_ language: GoatSupportedLocale) -> [String] {
            let locale = Locale(identifier: language.rawValue)
            return [GoatBotLivePhase.thinking, .working, .wrappingUp].map { $0.localizedLabel(locale: locale) }
                + [BotL10n.files(locale), BotL10n.findInConversation(locale), BotL10n.closeFind(locale), BotL10n.botUnavailable(locale)]
                + [BotL10n.untitledThread(locale), BotL10n.loadEarlierMessages(locale), BotL10n.loadingEarlierMessages(locale)]
                + [BotL10n.earlierMessagesFailed(locale), BotL10n.sendQueuedDenied(locale), BotL10n.pairToManageRoutines("Studio", locale)]
        }
        for language in GoatSupportedLocale.allCases where language != .en {
            for (word, english) in zip(words(language), words(.en)) { XCTAssertNotEqual(word, english, language.rawValue) }
        }
        XCTAssertEqual(GoatSupportedLocale.allCases.map { BotL10n.home(Locale(identifier: $0.rawValue)) }, [
            "Start", "Home", "Inicio", "Accueil", "ホーム", "홈", "Início", "Главная", "首页",
        ])
    }

    // MARK: - Fixtures

    private func firstSends(_ calls: Build23BotCalls) async -> [Build23BotCalls.Send] {
        let deadline = ContinuousClock.now.advanced(by: .seconds(3))
        // discipline-allow: test-fixed-sleep looks again until the condition holds, with a deadline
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

/// A Keychain that cannot be read while it is locked.
final class Build24Keychain: KeychainStorageBackend, @unchecked Sendable {
    let isLocked = Build24Box(false)
    private let inner = InMemoryKeychainBackend()

    func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome { isLocked.value ? .interactionNotAllowed : inner.copyMatching(query) }
    func upsert(_ item: NativeKeychainWriteItem) -> OSStatus { inner.upsert(item) }
    func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus { inner.delete(query) }
}
