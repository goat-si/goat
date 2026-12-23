import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 25 lane I8: Notes without a service (DM-01), failed pairings explained (PL-01), a phone the computer removed
/// (PL-02), no GOAT 1 fields (PL-04), the notification card (AP-08), and branching on another machine (#7061).
@MainActor
final class Build25PairingNotesRemoteBranchTests: XCTestCase {
    private nonisolated static let hub = "env-b25-hub"
    private static let hubNode = "abcdefghijklmnopqrstuvwxyz"
    private nonisolated static let other = "env-b25-other"
    private static let otherNode = "bbcdefghijklmnopqrstuvwxyz"
    private static let peer = "peer-b25"
    private static let en = Locale(identifier: "en_US")
    private static let ko = Locale(identifier: "ko_KR")
    private nonisolated static let hash = String(repeating: "a", count: 64)

    // MARK: - Set-up

    private func makeClient() async throws -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([(Self.hub, Self.hubNode, "Studio"), (Self.other, Self.otherNode, "Mini")].map { env, node, name in
            PersistedPairedMachineRecord(
                environmentID: env, nodeID: node, displayName: name,
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: ["https://relay.example.test"], direct: [], hostAddress: "", routeKindRaw: "pen_relay"
            )
        })
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        client.workspaceBurstCoalesceNanoseconds = 0
        _ = try await client.loadWorkspaceSnapshot()
        for (env, node) in [(Self.hub, Self.hubNode), (Self.other, Self.otherNode)] {
            if !bridge.openedSockets.contains(where: { $0.nodeID == node }) { _ = try await client.reconnectMachine(id: env) }
            let socket = try XCTUnwrap(bridge.openedSockets.last { $0.nodeID == node }?.socketID)
            bridge.triggerWake(with: NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: env, socketID: socket, state: "connected", detail: nil)], hasMore: false
            ))
            await client.waitForDrainIdle()
            emit(["type": "phone_hello", "scopes": ["orchestration:read", "orchestration:operate"]], env, bridge)
        }
        await client.waitForDrainIdle()
        return (client, bridge)
    }

    private func socket(_ env: String, _ bridge: FakeNativeClientBridge) -> String {
        bridge.openedSockets.last { $0.nodeID == (env == Self.hub ? Self.hubNode : Self.otherNode) }?.socketID ?? ""
    }

    private func emit(_ frame: [String: Any], _ env: String, _ bridge: FakeNativeClientBridge) {
        bridge.emitInboundFrame(environmentID: env, socketID: socket(env, bridge), rawJSON: Self.json(frame))
    }

    private nonisolated static func json(_ value: [String: Any]) -> String { LiveGoatCoreClientProjections.encodeJSON(value) }

    private func waitUntil(_ what: String, _ condition: () -> Bool) async {
        let deadline = ContinuousClock.now + .seconds(10)
        while !condition(), ContinuousClock.now < deadline {
            // discipline-allow: test-fixed-sleep polls the condition with a deadline; it never reads a result after a fixed wait
            try? await Task.sleep(for: .milliseconds(5))
        }
        XCTAssertTrue(condition(), what)
    }

    // MARK: - DM-01 Notes

    func testNotesIsOfferedOnlyAfterAComputerAnswersItsNotesService() async throws {
        let (client, bridge) = try await makeClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        workspace.navigator.registry.register(.notes) { _ in EmptyView() }
        XCTAssertNil(LibraryTabView.openNotesAction(workspace: workspace), "Nothing said it has Notes")

        bridge.rpcStructuredResponder = { method, _ in
            if method == "notes.list" { return (false, nil, "bad_frame", "unknown variant notes.list") }
            return (true, "{}", nil, nil)
        }
        _ = try? await client.loadNotesFeed(environmentID: Self.hub)
        XCTAssertFalse(client.offersNotes)
        XCTAssertFalse(client.offersNotes(environmentID: Self.hub), "Start work stays hidden too")
        XCTAssertNil(LibraryTabView.openNotesAction(workspace: workspace), "A GOAT 2 host refuses the call")

        bridge.rpcStructuredResponder = { _, _ in (true, #"{"notes":[]}"#, nil, nil) }
        _ = try await client.loadNotesFeed(environmentID: Self.other)
        XCTAssertTrue(client.offersNotes(environmentID: Self.other))
        XCTAssertFalse(client.offersNotes(environmentID: Self.hub), "One computer's service says nothing about another")
        XCTAssertNotNil(LibraryTabView.openNotesAction(workspace: workspace))
    }

    // MARK: - PL-01 Failed pairing

    private final class FailingLive: PenPairingLiveClient, @unchecked Sendable {
        let error: any Error
        init(_ error: any Error) { self.error = error }
        func pairPenLink(
            _ link: String, isCurrent: (@Sendable () -> Bool)?, onVerificationCode: @escaping @Sendable (String) -> Void
        ) async throws -> MachineSummary { throw error }
        func cancelActivePenPairing() {}
    }

    private struct PlainError: Error, LocalizedError {
        let text: String
        var errorDescription: String? { text }
    }

    private func card(for error: any Error) async throws -> PenPairingView? {
        let service = GoatCorePenPairingService(client: PreviewGoatCoreClient(), live: FailingLive(error))
        return try await service.pair(payload: "goat2://pair?pen=AAAA", onView: { _ in })
    }

    func testAFailedPairingSaysWhatToDoInsteadOfTheTransportText() async throws {
        let cases: [(String, PairingFailureReason)] = [
            ("ERR_PEN_OPEN: machine offline (4404)", .machineOffline),
            ("ERR_PEN_REFUSED: the node refused this phone (4401)", .inviteRefused),
            ("ERR_PEN_REFUSED: ERR_PEN_UNREGISTERED: the machine is not registered right now (4401)", .machineOffline),
            ("ERR_PEN_OPEN: relay refused the connection (4403)", .relayRefused),
            ("ERR_PEN_OVER_CAP: the account monthly metered relay cap is reached (4430)", .relayLimit),
            ("ERR_PEN_OPEN: timed out (4408)", .unreachable),
            ("ERR_PEN_OPEN: no direct path answered", .unreachable),
            ("ERR_PEN_OPEN: connection closed (1006)", .dropped),
            ("pairing: the pairing stream is closed", .dropped),
            ("something the app does not know", .unknown),
        ]
        for (text, reason) in cases {
            let view = try await card(for: PlainError(text: text))
            XCTAssertEqual(view, .notPaired(reason: reason.rawValue), text)
            for locale in [Self.en, Self.ko] {
                let shown = PairingCopy.notPaired(reason: reason.rawValue, isOffline: false, locale: locale).message
                XCTAssertFalse(shown.contains("ERR_") || shown.contains("(44") || shown.contains(reason.rawValue), shown)
            }
        }
        let korean = PairingCopy.notPaired(reason: PairingFailureReason.machineOffline.rawValue, isOffline: false, locale: Self.ko)
        XCTAssertTrue(korean.message.hasPrefix("컴퓨터가 지금 연결되어 있지 않습니다."), korean.message)
    }

    func testTheInvitesOwnAddressesDecideWhichNetworkToCheck() {
        let error = PlainError(text: "ERR_PEN_OPEN: no direct path answered")
        XCTAssertEqual(PairingFailureReason.classify(error, direct: ["192.168.1.4:47021"]), .localNetworkUnreachable)
        XCTAssertEqual(PairingFailureReason.classify(error, direct: ["100.101.1.2:47021"]), .tailscaleUnreachable)
        XCTAssertEqual(PairingFailureReason.classify(error, direct: ["[fd7a:115c:a1e0::1]:47021"]), .tailscaleUnreachable)
        XCTAssertEqual(PairingFailureReason.classify(error, direct: []), .unreachable)
        for reason in PairingFailureReason.allCases {
            let shown = PairingCopy.notPaired(reason: reason.rawValue, isOffline: false, locale: Self.en)
            XCTAssertEqual(shown.showLocalNetworkSettings, reason == .localNetworkUnreachable, "\(reason)")
        }
    }

    /// Each invite goes through the real parser first, as a scan does.
    func testAnInviteThatCannotBeReadSaysWhich() async throws {
        let cases: [(payload: String, reason: PairingFailureReason)] = [
            (Self.penPayload(expires: 1_700_000_000), .codeExpired),
            (Self.penPayload(relay: "https://relay.elsewhere.example"), .relayNotAllowed),
            (Self.penPayload(version: 3), .appOutdated),
            (String(Self.penPayload().dropLast(8)), .codeDamaged),
        ]
        for (payload, reason) in cases {
            let link = "goat2://pair?pen=\(payload)"
            do {
                _ = try LiveGoatCoreClientPairing.parsePairingLink(link)
                XCTFail("\(reason) is not readable")
            } catch {
                let service = GoatCorePenPairingService(client: PreviewGoatCoreClient(), live: FailingLive(error))
                let view = try await service.pair(payload: link, onView: { _ in })
                XCTAssertEqual(view, .notPaired(reason: reason.rawValue))
            }
        }
        XCTAssertNoThrow(try LiveGoatCoreClientPairing.parsePairingLink("goat2://pair?pen=\(Self.penPayload())"))
    }

    /// An invite opened with the iOS Camera is read before anything dials, on its own path.
    func testAnInviteFromTheCameraSaysWhyItCannotBeUsed() async {
        let cases: [(payload: String, reason: PairingFailureReason?)] = [
            (Self.penPayload(expires: 1_700_000_000), .codeExpired),
            (Self.penPayload(relay: "https://relay.elsewhere.example"), .relayNotAllowed),
            (Self.penPayload(version: 3), .appOutdated),
            (Self.penPayload(), nil),
        ]
        for (payload, reason) in cases {
            let client = PreviewGoatCoreClient()
            let model = PairingViewModel(client: client, identity: .preview, route: AddEnvironmentRoute(penDeepLink: payload))
            await model.load()
            XCTAssertEqual(model.incomingLink == .invalid, reason != nil, "\(String(describing: model.incomingLink))")
            XCTAssertEqual(model.incomingLinkProblem, reason)
            guard let reason else { continue }
            let shown = PairingCopy.incomingInvalid(model.incomingLinkProblem, locale: Self.ko)
            XCTAssertEqual(shown, reason.message(locale: Self.ko))
            XCTAssertNotEqual(shown, reason.message(locale: Self.en))
        }
        XCTAssertEqual(PairingCopy.incomingInvalid(nil, locale: Self.en), "Invalid pairing link. Scan the QR code again.")
        XCTAssertEqual(PairingCopy.incomingInvalid(nil, locale: Self.ko), "페어링 링크가 올바르지 않습니다. QR 코드를 다시 스캔하세요.")
    }

    func testASentenceForPeopleIsKept() async throws {
        let sentence = "Unlock your iPhone to complete Keychain cutover before pairing machine."
        do {
            _ = try await card(for: GoatCoreError.rpcFailure(message: sentence))
            XCTFail("It is shown as an error")
        } catch let failure as PenPairingFailure {
            XCTAssertEqual(failure, .message(sentence))
        }
    }

    func testTheComputersNoIsShownAsARefusal() async throws {
        let qr = ParsedPenQrPayload(
            version: 2, nodeID: Self.hubNode, serverNoisePubB64: "pub", secretB64: "secret", expiresAtUnixSeconds: 1_900_000_000,
            relays: ["wss://relay.example.test"], direct: []
        )
        let answers: [(post: Int, poll: Int, body: String, view: PenPairingView)] = [
            (409, 0, #"{"reason":"expired"}"#, .refused(reason: "expired")),
            (202, 409, #"{"reason":"declined"}"#, .refused(reason: "declined")),
            (202, 409, #"{"reason":"full"}"#, .refused(reason: "full")),
            (429, 0, #"{"reason":"too_many_pending"}"#, .notPaired(reason: PairingFailureReason.tooManyRequests.rawValue)),
            (400, 0, "", .notPaired(reason: PairingFailureReason.hostRejected.rawValue)),
        ]
        for answer in answers {
            let bridge = FakeNativeClientBridge()
            bridge.pairHttpResponder = { method, _, _ in
                let status = method == "POST" ? answer.post : answer.poll
                return PenPairingHttpResponse(status: .init(status), bodyText: answer.body)
            }
            let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
            do {
                _ = try LiveGoatCoreClientPairing.pairWithPenQR(qr: qr, bridge: bridge, store: store)
                XCTFail("\(answer.post) does not pair")
            } catch {
                let view = try await card(for: error)
                XCTAssertEqual(view, answer.view)
            }
        }
        XCTAssertEqual(PairingCopy.refusal("declined", locale: Self.ko), "컴퓨터에서 페어링을 거절했습니다.")
    }

    func testEveryNewSentenceIsInAllNineLanguages() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let data = try Data(contentsOf: root.appendingPathComponent("Resources/Localizable.xcstrings"))
        let strings = try XCTUnwrap((JSONSerialization.jsonObject(with: data) as? [String: Any])?["strings"] as? [String: Any])
        for reason in PairingFailureReason.allCases {
            let entry = try XCTUnwrap(strings[reason.rawValue] as? [String: Any], reason.rawValue)
            let values = try XCTUnwrap(entry["localizations"] as? [String: Any])
            XCTAssertEqual(Set(values.keys), ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"], reason.rawValue)
            let english = ((values["en"] as? [String: Any])?["stringUnit"] as? [String: Any])?["value"] as? String
            XCTAssertEqual(reason.message(locale: Self.en), english)
        }
    }

    // MARK: - PL-02 A phone the computer removed

    private func row(_ id: String, env: String) -> NativeOutboxEntryRecord {
        NativeOutboxEntryRecord(
            entryID: id, clientRequestID: "cid-\(id)", environmentID: env, scopeID: "thr-1", kind: .threadMessage,
            payloadJSON: #"{"threadId":"thr-1","text":"old"}"#, status: "queued", lastError: nil, createdAtMs: 1
        )
    }

    private func close(_ env: String, refusal: String?, _ client: LiveGoatCoreClient, _ bridge: FakeNativeClientBridge) async {
        let detail = "closeCode=4401" + (refusal.map { " refusalReason=\($0)" } ?? "")
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: env, socketID: socket(env, bridge), state: "closed", detail: detail)], hasMore: false
        ))
        await client.waitForDrainIdle()
        await LiveRevokedMachinePurges.shared.wait(client: client, environmentID: env)
    }

    private func saveThings(_ client: LiveGoatCoreClient, _ bridge: FakeNativeClientBridge) {
        // The store is shared, and a test with the Rust bridge leaves its own database attached, which is closed by now.
        GoatArtifactRustStore.shared.attachPersistentBackend(InMemoryArtifactKVBackend())
        bridge.outboxEntries = [row("mine", env: Self.hub), row("theirs", env: Self.other)]
        for env in [Self.hub, Self.other] {
            ComposerDraftStore.live.setDraft("unsent", attachments: [], for: ComposerDraftStore.key(environmentID: env, threadID: "thr-1"))
            client.lock.withLock { client.cachedBotsRawJSONByEnv[env] = "[]" }
            GoatArtifactRustStore.shared.applyListSnapshot(environmentID: env, records: [Self.artifact], complete: true, nowMs: Self.nowMs)
        }
        addTeardownBlock { @MainActor in
            for env in [Self.hub, Self.other] {
                ComposerDraftStore.live.setDraft("", attachments: [], for: ComposerDraftStore.key(environmentID: env, threadID: "thr-1"))
            }
            ComposerDraftStore.live.flush()
        }
    }

    private static let nowMs = Int64(Date().timeIntervalSince1970 * 1_000)
    private static let artifact = ArtifactRecord(
        artifactId: "art_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", title: "Plan", kind: "markdown", latestVersion: 1,
        latestVersionId: "artv_11111111111111111111111111111111", updatedAt: Date(), createdAt: Date(), pinnedCount: 0
    )

    private func savedArtifacts(_ env: String) -> Int {
        GoatArtifactRustStore.shared.cachedList(environmentID: env, nowMs: Self.nowMs)?.records.count ?? 0
    }

    private func draft(_ env: String) -> String? {
        ComposerDraftStore.live.draft(for: ComposerDraftStore.key(environmentID: env, threadID: "thr-1"))?.text
    }

    func testARemovedPhoneForgetsThatComputerAndKeepsItsRow() async throws {
        let (client, bridge) = try await makeClient()
        saveThings(client, bridge)
        await close(Self.hub, refusal: "unlisted", client, bridge)

        XCTAssertEqual(bridge.outboxEntries.map(\.entryID), ["theirs"])
        XCTAssertNil(draft(Self.hub))
        XCTAssertEqual(draft(Self.other), "unsent")
        XCTAssertEqual(savedArtifacts(Self.hub), 0)
        XCTAssertEqual(savedArtifacts(Self.other), 1)
        XCTAssertEqual(client.lock.withLock { Set(client.cachedBotsRawJSONByEnv.keys) }, [Self.other])
        let row = try XCTUnwrap(client.directPairedMachinesSnapshot().first { $0.nodeId == Self.hub }, "The row says why")
        XCTAssertTrue(row.refused)
        XCTAssertEqual(client.lock.withLock { client.connectionStatusByEnv[Self.hub] }, .authExpired)
    }

    // MARK: - PL-02 The bots saved from a removed computer

    private static let machines = [hub, other].map {
        MachineSummary(id: $0, name: $0, transportLabel: "", status: .offline, activeThreadCount: 0)
    }

    private static func bot(_ machineID: String) -> BotRosterItem {
        BotRosterItem(
            id: "bot-of-\(machineID)", name: "Bot", roleSummary: "", machineID: machineID, activityState: .idle, needsYou: false, unreadCount: 0,
            activeThreadID: nil, face: BotFaceDescriptor(shape: "cat", color: "#5C9A57", isGoat: false)
        )
    }

    /// A Bots tab that restored the saved bots of both computers, as after a launch without a connection.
    private func restoredBotsTab() async -> BotsViewModel {
        let cache = BotRosterDiskCache.shared, faces = BotKnownFaces.shared
        addTeardownBlock {
            for env in [Self.hub, Self.other] {
                cache.removeMachine(env)
                await faces.removeMachine(env)
            }
            await cache.waitForPendingIO()
        }
        let tab = BotsViewModel(computerID: Self.hub)
        tab.recordLiveRoster([Self.bot(Self.hub), Self.bot(Self.other)])
        await tab.preloadOfflineBotsIfNeeded(for: Self.machines)
        XCTAssertEqual(tab.preloadedOfflineBots.map(\.machineID), [Self.hub, Self.other])
        return tab
    }

    private func assertOnlyTheOthersBotsAreLeft(_ tab: BotsViewModel, line: UInt = #line) async {
        XCTAssertEqual(tab.preloadedOfflineBots.map(\.machineID), [Self.other], "on screen", line: line)
        XCTAssertEqual(tab.cachedOfflineBots(for: Self.machines).map(\.machineID), [Self.other], "in memory", line: line)
        for env in [Self.hub, Self.other] {
            let face = BotKnownFaces.shared.face(machineID: env, botID: Self.bot(env).id)
            XCTAssertEqual(face != nil, env == Self.other, "face of \(env)", line: line)
        }
        await BotRosterDiskCache.shared.waitForPendingIO()
        for scope in [Self.hub, ""] {
            let saved = BotRosterDiskCache().loadOfflineBots(scopeKey: scope, machines: Self.machines)
            XCTAssertEqual(saved.map(\.machineID), [Self.other], "on disk", line: line)
        }
    }

    func testTheBotsOfAComputerThatRemovedThisPhoneDisappear() async throws {
        let (client, bridge) = try await makeClient()
        let tab = await restoredBotsTab()
        await close(Self.hub, refusal: "unlisted", client, bridge)
        await assertOnlyTheOthersBotsAreLeft(tab)
    }

    func testAnyOtherRefusalKeepsTheSavedBots() async throws {
        let (client, bridge) = try await makeClient()
        let tab = await restoredBotsTab()
        await close(Self.hub, refusal: nil, client, bridge)
        XCTAssertEqual(tab.preloadedOfflineBots.count, 2)
        let saved = BotRosterDiskCache.shared.loadOfflineBots(scopeKey: Self.hub, machines: Self.machines)
        XCTAssertEqual(saved.map(\.machineID), [Self.hub, Self.other])
    }

    func testTheBotsOfAComputerRemovedByHandDisappear() async throws {
        let (client, _) = try await makeClient()
        let tab = await restoredBotsTab()
        _ = try await client.removeMachine(id: Self.hub)
        await assertOnlyTheOthersBotsAreLeft(tab)
    }

    /// The tab skips a roster it saved before. After a removal that roster is no longer on disk.
    func testTheSameBotsAreSavedAgainAfterPairingAgain() async throws {
        let (client, _) = try await makeClient()
        let tab = await restoredBotsTab()
        _ = try await client.removeMachine(id: Self.hub)
        tab.recordLiveRoster([Self.bot(Self.hub), Self.bot(Self.other)])
        let saved = BotRosterDiskCache.shared.loadOfflineBots(scopeKey: Self.hub, machines: Self.machines)
        XCTAssertEqual(saved.map(\.machineID), [Self.hub, Self.other])
    }

    /// The core refuses to delete a message that is being sent, so one can outlive the purge.
    func testPairingThatComputerAgainSendsNothingOld() async throws {
        let (client, bridge) = try await makeClient()
        await close(Self.hub, refusal: "unlisted", client, bridge)
        bridge.outboxEntries = [row("was-in-flight", env: Self.hub), row("theirs", env: Self.other)]
        bridge.pairHttpResponder = { _, _, _ in
            PenPairingHttpResponse(status: 200, bodyText: Self.json(["environmentId": Self.hub, "label": "Studio"]))
        }
        let machine = try await client.pairMachine(input: .qrPayload("goat2://pair?pen=\(Self.penPayload())"))
        XCTAssertEqual(machine.id, Self.hub)
        XCTAssertEqual(bridge.outboxEntries.map(\.entryID), ["theirs"])
        XCTAssertFalse(LiveRemovedMachines.shared.contains(client: client, environmentID: Self.hub))
        XCTAssertEqual(client.directPairedMachinesSnapshot().first { $0.nodeId == Self.hub }?.refused, false)
    }

    /// A version 2 invite: node id, two keys, expiry, one relay, one Tailscale address.
    private static func penPayload(
        version: UInt8 = 2, expires expiry: UInt32 = 1_900_000_000, relay origin: String = "https://158-180-76-7.sslip.io"
    ) -> String {
        let relay = Array(origin.utf8)
        var bytes: [UInt8] = [version] + [UInt8](repeating: 0x11, count: 16) + [UInt8](repeating: 0x22, count: 32) + [UInt8](repeating: 0x33, count: 32)
        bytes += [24, 16, 8, 0].map { UInt8((expiry >> $0) & 0xFF) } + [1, UInt8(relay.count)] + relay + [1, 4, 100, 64, 1, 9, 0xB7, 0xAD]
        return Data(bytes).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }

    func testARestartingComputerKeepsEverything() async throws {
        for refusal in ["unregistered", nil] {
            let (client, bridge) = try await makeClient()
            saveThings(client, bridge)
            await close(Self.hub, refusal: refusal, client, bridge)
            XCTAssertEqual(Set(bridge.outboxEntries.map(\.entryID)), ["mine", "theirs"], "\(refusal ?? "none")")
            XCTAssertEqual(draft(Self.hub), "unsent")
            XCTAssertEqual(savedArtifacts(Self.hub), 1)
        }
    }

    // MARK: - PL-04 No GOAT 1 fields

    private func makeModel(
        pen: SpyPenPairingService = SpyPenPairingService(), client: SpyPairingClient = SpyPairingClient(),
        notifications: (any LocalNotificationControlling)? = nil
    ) async -> PairingViewModel {
        let model = PairingViewModel(client: client, identity: .preview, services: PairingServices(
            pen: pen, approvalScan: { _ in .notApprovalQR }, camera: SpyCameraAccess(), clipboard: SpyClipboard(),
            hubStore: SpyHubStore(), isNetworkOffline: { false }, notifications: notifications
        ))
        await model.load()
        return model
    }

    func testAGoat1LinkIsExplainedAndNeverPairs() async {
        let pen = SpyPenPairingService(), client = SpyPairingClient()
        let model = await makeModel(pen: pen, client: client)
        await model.handleScan("https://hub.example.com/#token=abc")
        XCTAssertEqual(model.penError, PairingCopy.hubLinkUnsupported())
        model.penLinkChanged("http://192.168.1.4:3773/#token=abcd")
        XCTAssertNil(model.penError)
        await model.submitPenLink()
        XCTAssertEqual(model.penError, PairingCopy.hubLinkUnsupported())
        XCTAssertEqual(pen.pairCalls, [])
        XCTAssertEqual(client.pairCalls, [])
        XCTAssertFalse(Mirror(reflecting: model).children.contains { ["_hostInput", "_codeInput"].contains($0.label ?? "") })
    }

    // MARK: - AP-08 Notification card

    private final class SpyNotifications: LocalNotificationControlling {
        var permission: SettingsNotificationPermission
        let answer: SettingsNotificationPermission
        private(set) var requests = 0
        init(_ permission: SettingsNotificationPermission, answer: SettingsNotificationPermission = .enabled) {
            self.permission = permission
            self.answer = answer
        }
        func currentPermission() async -> SettingsNotificationPermission { permission }
        func requestPermission() async -> LocalNotificationRequestOutcome {
            requests += 1
            permission = answer
            return answer == .enabled ? .granted : .denied
        }
        func sendTestNotification() async -> Bool { false }
    }

    func testTheNotificationCardAsksOnceAndLeavesWhenItIsDone() async {
        let granted = SpyNotifications(.undetermined)
        let model = await makeModel(notifications: granted)
        XCTAssertEqual(granted.requests, 0, "Opening the page asks nothing")
        XCTAssertTrue(model.showsNotificationCard)
        await model.enableNotifications()
        XCTAssertEqual(granted.requests, 1)
        XCTAssertFalse(model.showsNotificationCard)

        let denied = SpyNotifications(.undetermined, answer: .disabled)
        let refused = await makeModel(notifications: denied)
        await refused.enableNotifications()
        XCTAssertEqual(refused.notificationPermission, .disabled)
        XCTAssertTrue(refused.showsNotificationCard, "It points to Settings now")
        await refused.enableNotifications()
        XCTAssertEqual(denied.requests, 1, "iOS shows its question once")
        denied.permission = .enabled
        await refused.refreshNotificationPermission()
        XCTAssertFalse(refused.showsNotificationCard, "Turned on in Settings")

        let quiet = await makeModel(notifications: SpyNotifications(.enabled))
        XCTAssertFalse(quiet.showsNotificationCard)
        let none = await makeModel()
        XCTAssertFalse(none.showsNotificationCard)
    }

    /// The page the app opens, with the services it ships with.
    func testTheShippingPageHasTheNotificationCard() async {
        let system = PairingServices.notificationCenter
        defer { PairingServices.notificationCenter = system }
        PairingServices.notificationCenter = { SpyNotifications(.undetermined) }
        for client in [PreviewGoatCoreClient(), UnconfiguredGoatCoreClient()] as [any GoatCoreClientProtocol] {
            let model = PairingViewModel(client: client, identity: .preview)
            await model.load()
            XCTAssertTrue(model.showsNotificationCard, "\(type(of: client))")
        }
    }

    /// Draws the page's states. Set PAIRING_EVIDENCE_DIR to write PNGs.
    func testThePageDrawsTheCardTheFailureAndTheLinkField() async throws {
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (.dark, .dark, "dark")] {
            for locale in [Self.en, Self.ko] {
                let asking = await makeModel(notifications: SpyNotifications(.undetermined))
                asking.toggleAdvanced()
                let failed = await makeModel(
                    pen: SpyPenPairingService(final: .notPaired(reason: PairingFailureReason.localNetworkUnreachable.rawValue)),
                    notifications: SpyNotifications(.disabled)
                )
                await failed.handleScan("goat2://pair?pen=" + String(repeating: "B", count: 120))
                await failed.activePenTask?.value
                let plain = await makeModel()
                plain.toggleAdvanced()
                var heights: [String: Int] = [:]
                for (name, model) in [("asking", asking), ("failed", failed), ("plain", plain)] {
                    let view = AddEnvironmentContent(viewModel: model, onOpenSettings: {})
                        .padding(16)
                        .frame(width: 393, alignment: .topLeading)
                        .fixedSize(horizontal: false, vertical: true)
                        .background(palette.screen.color)
                        .environment(\.goatPalette, palette)
                        .environment(\.colorScheme, scheme)
                        .environment(\.locale, locale)
                    let renderer = ImageRenderer(content: view)
                    renderer.scale = 2
                    let image = try XCTUnwrap(renderer.cgImage)
                    heights[name] = image.height
                    guard let dir = ProcessInfo.processInfo.environment["PAIRING_EVIDENCE_DIR"] else { continue }
                    let language = locale.identifier.prefix(2)
                    let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-b25-pairing-\(name)-\(language)-\(suffix).png")
                    let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                    CGImageDestinationAddImage(destination, image, nil)
                    XCTAssertTrue(CGImageDestinationFinalize(destination))
                }
                XCTAssertGreaterThan(try XCTUnwrap(heights["asking"]), try XCTUnwrap(heights["plain"]) + 160, "The card is drawn")
            }
        }
    }

    // MARK: - #7061 Branching on another machine

    private static let rewind: [String: Any] = ["threadId": "thr-1", "targetRunId": "run-2", "newText": "again"]
    private static let preview: [String: Any] = ["threadId": "thr-1", "checkpointId": "turn:1", "dryRun": true]

    private func flags(_ status: [String: Any]) throws -> MobileWireRemoteCommandGateFlags {
        try MobileWireRoutingBridge.parseRemoteGateFlags(fromHostStatusJSON: Self.json(status.merging(["type": "host_status"]) { $1 }))
    }

    func testOnlyTheHostsOwnTrueOpensTheBranchFrames() throws {
        let canRoute = MobileWireRemoteBranching.coreRoutesBranching
        let open = try flags(["remoteConversationBranching": true])
        XCTAssertEqual(open.remoteConversationBranching, canRoute)
        let closed: [MobileWireRemoteCommandGateFlags?] = [
            nil, try flags([:]), try flags(["remoteConversationBranching": false]), try flags(["remoteConversationBranching": 1]),
            try flags(["conversationBranching": true, "remotePanels": true]),
        ]
        for (method, params) in [
            ("rewind_branch", Self.rewind), ("switch_branch", ["threadId": "thr-1", "targetRunId": "run-2"]), ("checkpoint_restore", Self.preview),
        ] {
            let json = Self.json(params)
            XCTAssertEqual(MobileWireRoutingBridge.methodSupportsRemoteMachine(method, gateFlags: open), canRoute, method)
            XCTAssertEqual(MobileWireRoutingBridge.isPhoneAllowedRemoteMachineMethod(method, paramsJSON: json, gateFlags: open), canRoute, method)
            XCTAssertEqual(try? envelopeMachine(method, json, open), canRoute ? Self.peer : nil, method)
            for flags in closed {
                XCTAssertFalse(MobileWireRoutingBridge.methodSupportsRemoteMachine(method, gateFlags: flags), method)
                XCTAssertFalse(MobileWireRoutingBridge.isPhoneAllowedRemoteMachineMethod(method, paramsJSON: json, gateFlags: flags), method)
                XCTAssertThrowsError(try envelopeMachine(method, json, flags), method) {
                    XCTAssertEqual($0 as? MobileWireRoutedRpcError, .remoteUnsupported(method: method))
                }
            }
        }
    }

    func testWhatAPhoneMayNotSendStaysClosedOnAnOpenHost() throws {
        let open = MobileWireRoutingBridge.allSupportedRemoteCommandGateFlags()
        var write = Self.preview
        write["dryRun"] = false
        var bare = Self.preview
        bare["dryRun"] = nil
        var number = Self.preview
        number["dryRun"] = 1
        var unplanned = Self.rewind
        unplanned["restoreCheckpointTurn"] = 1
        for (method, params) in [
            ("checkpoint_redo", ["threadId": "thr-1", "redoId": "r"]), ("checkpoint_restore", write), ("checkpoint_restore", bare),
            ("checkpoint_restore", number), ("rewind_branch", unplanned),
        ] as [(String, [String: Any])] {
            let json = Self.json(params)
            XCTAssertFalse(MobileWireRoutingBridge.isPhoneAllowedRemoteMachineMethod(method, paramsJSON: json, gateFlags: open), json)
            XCTAssertThrowsError(try envelopeMachine(method, json, open), json)
        }
        XCTAssertFalse(MobileWireRoutingBridge.methodSupportsRemoteMachine("checkpoint_redo"))
        XCTAssertFalse(MobileWireRoutingBridge.methodSupportsRemoteMachine("checkpoint_redo", gateFlags: open))
        unplanned["expectedPlanHash"] = Self.hash
        XCTAssertEqual(
            MobileWireRoutingBridge.isPhoneAllowedRemoteMachineMethod("rewind_branch", paramsJSON: Self.json(unplanned), gateFlags: open),
            MobileWireRemoteBranching.coreRoutesBranching
        )
    }

    func testTheOtherGatesSurviveTheTripThroughTheCore() throws {
        var some = MobileWireRemoteCommandGateFlags()
        some.remoteMemory = true
        let machine = RemoteMachineWireTarget(nodeID: Self.peer, name: "Studio")
        func isBlocked(_ method: String) throws -> Bool {
            try MobileWireRoutingBridge.checkRemoteCommandGate(method: method, paramsJSON: "{}", machine: machine, gateFlags: some) != nil
        }
        XCTAssertFalse(try isBlocked("memory_list_files"))
        XCTAssertTrue(try isBlocked("device_settings"))
        some.remoteConversationBranching = true
        XCTAssertFalse(try isBlocked("memory_list_files"))
        XCTAssertTrue(try isBlocked("device_settings"))
    }

    private func envelopeMachine(_ method: String, _ json: String, _ flags: MobileWireRemoteCommandGateFlags?) throws -> String? {
        try MobileWireRoutingBridge.buildRoutedRpcEnvelope(
            method: method, paramsJSON: json, targetNodeID: Self.peer, targetMachineName: "Peer", transportEnvID: Self.hub,
            reqID: "r", clientRequestID: "c", gateFlags: flags
        ).injectedMachine?.nodeID
    }

    /// The live path: the hub's host_status arrives on its socket, and the next frame follows it.
    func testALiveHostStatusOpensAndClosesTheRoute() async throws {
        let (client, bridge) = try await makeClient()
        let canRoute = MobileWireRemoteBranching.coreRoutesBranching
        emit(["type": "fleet_summary", "seq": 1, "homeNodeId": Self.hub, "machines": [[
            "machine": ["nodeId": Self.peer, "name": "Peer"], "enabled": true, "state": "online",
        ]]], Self.hub, bridge)
        await client.waitForDrainIdle()
        func route(_ method: String, _ params: [String: Any]) -> [String: Any]? {
            guard let route = try? client.resolveCanonicalRPCRoute(environmentID: Self.peer, method: method, paramsJSON: Self.json(params)),
                  route.isRelayed, route.transportEnvironmentID == Self.hub else { return nil }
            return LiveGoatCoreClientProjections.parseJSONObject(route.paramsJSON)
        }
        func preRouted(_ method: String, _ params: [String: Any]) -> Bool {
            let named = params.merging(["machine": ["nodeId": Self.peer, "name": "Peer"]]) { $1 }
            return (try? client.resolveCanonicalRPCRoute(environmentID: Self.hub, method: method, paramsJSON: Self.json(named))) != nil
        }
        XCTAssertNotNil(route("list_bots", [:]), "The peer is reachable")
        XCTAssertNil(route("rewind_branch", Self.rewind), "No status yet")
        XCTAssertFalse(preRouted("rewind_branch", Self.rewind))

        let status: [String: Any] = ["type": "host_status", "pressure": [:], "disk": [:], "admission": [:]]
        func send(_ isOn: Bool?) async {
            emit(isOn.map { status.merging(["remoteConversationBranching": $0]) { $1 } } ?? status, Self.hub, bridge)
            await client.waitForDrainIdle()
        }
        await send(true)
        let sent = route("rewind_branch", Self.rewind)
        XCTAssertEqual((sent?["machine"] as? [String: Any])?["nodeId"] as? String, canRoute ? Self.peer : nil)
        XCTAssertEqual(route("checkpoint_restore", Self.preview) != nil, canRoute)
        XCTAssertEqual(preRouted("switch_branch", ["threadId": "thr-1", "targetRunId": "run-2"]), canRoute)
        var write = Self.preview
        write["dryRun"] = false
        for (method, params) in [("checkpoint_redo", ["threadId": "thr-1", "redoId": "r"]), ("checkpoint_restore", write)] as [(String, [String: Any])] {
            XCTAssertNil(route(method, params), method)
            XCTAssertFalse(preRouted(method, params), method)
        }
        for isOn in [false, nil] {
            await send(true)
            await send(isOn)
            XCTAssertNil(route("rewind_branch", Self.rewind), "The host no longer says so")
            XCTAssertFalse(preRouted("rewind_branch", Self.rewind))
        }
    }
}
