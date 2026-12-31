import CryptoKit
import XCTest
@testable import GoatMobileiOSCore

/// The route rule behind a hub, over the real client and a fake connection.
@MainActor
final class SecretSealingRouteTests: XCTestCase {
    private func assertTrustOnly(_ check: SecretIntakeCheck, _ way: SecretPrivateWay?, _ what: String, line: UInt = #line) {
        guard case .hubUnconfirmed = check.reply else { return XCTFail("\(what): \(check.reply)", line: line) }
        XCTAssertNil(check.ticket, what, line: line)
        XCTAssertEqual(check.way, way, what, line: line)
    }

    func testAPinnedMachineWithACheckedOfferIsSealed() async throws {
        let world = SealedWorld.sealing()
        let check = try await world.open()
        guard case .sealed(let machine) = check.reply else { return XCTFail("\(check.reply)") }
        XCTAssertEqual([machine.name, machine.hub, machine.nodeID], ["Studio", "Hub", "macnode"])
        XCTAssertEqual(check.ticket?.deviceID, "phone-at-hub", "the phone's id at the hub")
        try await world.send(check)
        XCTAssertEqual(world.sent("answer_secret_envelope").count, 1)
        XCTAssertTrue(world.sent("answer_secret_request").isEmpty)
        let plain = try XCTUnwrap(JSONSerialization.jsonObject(with: try XCTUnwrap(world.sealing.prepared.first)) as? [String: String])
        XCTAssertEqual(plain, ["type": "save_login", "username": "jun", "password": sealedCanary])
        XCTAssertFalse(world.bridge.recordedRPCs.contains { $0.paramsJSON.contains(sealedCanary) || $0.paramsJSON.contains("jun") })
        XCTAssertTrue(world.sent("answer_secret_envelope")[0].contains(world.mac), "it names the machine that opens it")
    }

    func testWithoutAPinTheHubHasToBeTrusted() async throws {
        let world = SealedWorld()
        world.reply(offer: world.offer())
        assertTrustOnly(try await world.open(), .scan(environmentID: world.mac), "a direct record, no check there")
        world.client.lock.withLock { world.client.socketIDByEnv[world.mac] = "s-mac" }
        SecretIntakeCapability.shared.record(["type": "host_status", "secretIntake": true, "machineCheck": true], environmentID: world.mac)
        assertTrustOnly(try await world.open(), .checkCode(environmentID: world.mac), "that machine takes the check")
        world.client.lock.withLock { world.client.socketIDByEnv[world.mac] = nil }
        assertTrustOnly(try await world.open(), .scan(environmentID: world.mac), "the check needs a connection of its own")

        let stranger = SealedWorld { [SealedWorld.record($0.hub, "hubnode", 1, "Hub")] }
        stranger.reply(offer: stranger.offer())
        assertTrustOnly(try await stranger.open(), .scan(environmentID: nil), "no record of the machine")
    }

    func testTheHubItselfGetsOnlyTheTrustButton() async throws {
        // Another record with the hub's keys, under the target's id.
        let world = SealedWorld { [SealedWorld.record($0.hub, "hubnode", 1, "Hub"), SealedWorld.record($0.mac, "hubnode", 1, "Studio")] }
        world.pinMac(node: "hubnode", key: 1)
        world.reply(offer: world.offer(host: "hubnode"))
        assertTrustOnly(try await world.open(), nil, "the same node")
        XCTAssertTrue(world.sealing.prepared.isEmpty)
    }

    func testAPinWithoutAnOfferOffersTheSetup() async throws {
        let world = SealedWorld()
        world.pinMac()
        world.reply(kind: "hub_web_relayed")
        assertTrustOnly(try await world.open(), .setUp(hubID: world.hub), "no key at the hub, or an older machine")
        let store = SecretRouteStore()
        store.setWay(.setUp(hubID: world.hub), for: "k")
        XCTAssertNotNil(store.way("k"))
        store.noteHubHasKey(world.hub)
        XCTAssertNil(store.way("k"), "the hub has the key, so the machine is older")
    }

    func testAnOfferThatFailsTheCheckLocksAndSendsNothing() async throws {
        let world = SealedWorld()
        world.pinMac()
        for (offer, what) in [(world.offer(host: "hubnode"), "another machine"), (world.offer(request: "r2"), "another request"), (["meta": "x"], "damaged")] {
            world.reply(offer: offer)
            let check = try await world.open()
            XCTAssertEqual(check.reply, .offerRefused, what)
            XCTAssertNil(check.ticket, what)
            XCTAssertEqual(check.way, .scan(environmentID: world.mac), what)
            let state = await SecretRouteStore().check("k", details: nil) { check.reply }
            XCTAssertTrue(state.locksInput, what)
        }
        XCTAssertEqual(world.answers, 0)
    }

    func testWhatTheScreenShowsHasToMatchTheOffer() async throws {
        let world = SealedWorld.sealing()
        world.facts.origin = "https://b.example"
        let check = try await world.open()
        XCTAssertEqual(check.reply, .offerRefused)
    }

    // MARK: What a hub or an account could try

    func testAccountDataThatMovesTheHubToTheTargetsIdSealsNothing() async throws {
        let world = SealedWorld { [SealedWorld.record($0.hub, "hubnode", 1, "Hub")] }
        // The person checked the hub under its own id.
        world.pinMac(environmentID: world.hub, node: "hubnode", key: 1, source: .directPaired)
        // The account gives the same keys the target's id.
        try? world.client.admitCloudAccountMachine(
            environmentID: world.mac, nodeID: "hubnode", displayName: "Studio", remoteNoisePubB64: testKey(1), relays: [],
            phoneKey: "k", keyRef: "goat.native.cloud.identity.x"
        )
        world.client.lock.withLock { world.client.socketIDByEnv = [world.hub: "s-hub", world.mac: "s-hub2"] }
        world.reply(offer: world.offer(host: "hubnode"))
        let check = try await world.open()
        XCTAssertNil(check.ticket)
        if case .sealed = check.reply { XCTFail("sealed for the hub") }
        XCTAssertEqual(world.client.machinePins.pin(nodeID: "hubnode")?.environmentID, world.hub, "account data changes no pin")
    }

    func testAnAliasNeverLeadsToAnotherRecord() async throws {
        let world = SealedWorld { [SealedWorld.record($0.hub, "hubnode", 1, "Hub")] }
        world.pinMac(environmentID: world.hub, node: "hubnode", key: 1, source: .directPaired)
        world.client.frames.catalog.recordLocalNodeID(world.mac, forTransport: world.hub)
        world.reply(offer: world.offer(host: "hubnode"))
        let check = try await world.open()
        XCTAssertNil(check.ticket)
        assertTrustOnly(check, .scan(environmentID: nil), "the target has no record of its own")
    }

    func testAMachineFromTheAccountIsNeverSealedFor() async throws {
        let world = SealedWorld { [SealedWorld.record($0.hub, "hubnode", 1, "Hub")] }
        try world.client.admitCloudAccountMachine(
            environmentID: world.mac, nodeID: "macnode", displayName: "Studio", remoteNoisePubB64: testKey(2), relays: [],
            phoneKey: "k", keyRef: "goat.native.cloud.identity.x"
        )
        world.client.lock.withLock { world.client.socketIDByEnv = [world.hub: "s-hub"] }
        world.reply(offer: world.offer())
        XCTAssertNil(world.client.machinePins.pin(nodeID: "macnode"))
        assertTrustOnly(try await world.open(), .scan(environmentID: world.mac), "account data checks nothing")
    }

    func testAccountDataKeepsTheNameAndKeysOfACheckedMachine() throws {
        let world = SealedWorld()
        world.pinMac(environmentID: world.hub, node: "hubnode", key: 1)
        func admit(node: String, key: UInt8) throws {
            try world.client.admitCloudAccountMachine(
                environmentID: world.hub, nodeID: node, displayName: "Trusted Studio", remoteNoisePubB64: testKey(key), relays: ["wss://relay.example"],
                phoneKey: "k", keyRef: "goat.native.cloud.identity.x"
            )
        }
        try admit(node: "hubnode", key: 1)
        let record = world.client.lock.withLock { world.client.pairedMachines[world.hub] }
        XCTAssertEqual(record?.displayName, "Studio", "the name it was checked under")
        XCTAssertEqual(record?.relays, ["wss://relay.example"], "routes may change")
        XCTAssertThrowsError(try admit(node: "hubnode", key: 3))
        XCTAssertThrowsError(try admit(node: "othernode", key: 1))
        XCTAssertEqual(world.client.lock.withLock { world.client.pairedMachines[world.hub]?.nodeID }, "hubnode")
        // The check counts even when the record itself is gone.
        world.client.lock.withLock { world.client.pairedMachines[world.hub] = nil }
        XCTAssertThrowsError(try admit(node: "othernode", key: 1))
        XCTAssertThrowsError(try admit(node: "hubnode", key: 3))
        XCTAssertNil(world.client.lock.withLock { world.client.pairedMachines[world.hub] })
    }

    func testAPinIsForOneEnvironmentNodeAndKey() async throws {
        for (what, pin) in [
            ("an existing or restored record, without a check", { (_: SealedWorld) in }),
            ("another environment", { (world: SealedWorld) in world.pinMac(environmentID: "elsewhere") }),
            ("another key", { $0.pinMac(key: 9) }),
            ("another node", { $0.pinMac(node: "othernode") }),
        ] {
            let world = SealedWorld()
            XCTAssertTrue(world.keychain.values.keys.allSatisfy { !$0.contains(MachinePinStore.keyPrefix) })
            pin(world)
            world.reply(offer: world.offer())
            let check = try await world.open()
            XCTAssertNil(check.ticket, what)
        }
    }

    // MARK: Direct connections

    func testADirectAnswerStaysAsItIs() async throws {
        for hasOffer in [true, false] {
            let world = SealedWorld()
            world.pinMac(environmentID: world.hub, node: "hubnode", key: 1)
            world.reply(offer: hasOffer ? world.offer(host: "hubnode") : nil, kind: "direct_encrypted")
            let check = try await world.client.openSecretIntake(threadID: "\(world.hub)::thr-1", requestID: "r1", request: world.facts)
            guard case .intake(let intake) = check.reply else { return XCTFail("\(check.reply)") }
            XCTAssertEqual(intake.route.tier, .directEncrypted)
            XCTAssertNil(check.ticket, "nothing is sealed on a direct connection")
            try await world.client.answerThreadSecretRequest(threadID: "\(world.hub)::thr-1", requestID: "r1", submission: world.login, expectedKind: .login, pin: check.pin)
            XCTAssertEqual(world.sent("answer_secret_request").count, 1)
            XCTAssertTrue(world.sent("answer_secret_envelope").isEmpty)
        }
    }

    func testSavedCardsComeOverADirectConnectionOnly() async throws {
        let world = SealedWorld(), thread = "\(world.hub)::thr-1", site = "https://shop.example"
        world.facts = SecretRequestFacts(kind: "card", origin: site)
        world.reply(kind: "direct_encrypted", extra: ["vaultChoices": [["id": "sec_1", "name": "Visa", "origin": site]]])
        let check = try await world.client.openSecretIntake(threadID: thread, requestID: "r1", request: world.facts)
        XCTAssertNil(check.choices, "a card is no answer by reference")
        let card = try XCTUnwrap(check.cards.items.first), pin = try XCTUnwrap(check.pin)
        try await world.client.answerThreadSecretRequest(threadID: thread, requestID: "r1", card: card, code: "123", pin: pin)
        let sent = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(world.sent("answer_secret_request")[0]))
        XCTAssertEqual(sent["answer"] as? [String: String], ["type": "use_saved_card", "vaultItemId": "sec_1", "cvc": "123"])
        world.reply(kind: "direct_encrypted", extra: ["vaultSkip": "no_secret"])
        let without = try await world.client.openSecretIntake(threadID: thread, requestID: "r1", request: world.facts)
        XCTAssertEqual(without.reply, check.reply, "the same route, only without the card")
        world.reply(kind: "direct_encrypted", extra: ["vaultChoices": [["id": "sec_1", "name": "Visa", "origin": site]]])
        let behindHub = try await world.open()
        XCTAssertEqual([without.cards, behindHub.cards], [SavedCards(), SavedCards()], "a hub could make them up to get the code")
    }

    // MARK: Sending

    func testAClosedPromptSendsNothing() async throws {
        for (error, expected) in [(SecretApprovalError.cancelled, SealedAnswerError.cancelled), (.refused, .ownerNotConfirmed)] {
            let world = SealedWorld.sealing()
            world.client.secretSigner = FakeApprovalSigner(error: error)
            let check = try await world.open()
            do { try await world.send(check); XCTFail("sent") } catch { XCTAssertEqual(error as? SealedAnswerError, expected) }
            XCTAssertEqual(world.answers, 0)
            XCTAssertEqual(world.sealing.discardCount, 1)
        }
    }

    func testAReferenceStopsBeforeItIsSealed() async throws {
        let world = SealedWorld.sealing()
        let check = try await world.open()
        for value in ["op://Work/npm/token", "  OP://damaged"] {
            do { try await world.send(check, submission: InboxSecretSubmission(value: value)); XCTFail(value) }
            catch { XCTAssertEqual(error as? SealedAnswerError, .referenceRefused) }
        }
        XCTAssertTrue(world.sealing.prepared.isEmpty)
        XCTAssertEqual(world.answers, 0)
    }

    func testAnUnclearResultIsSaidAsSuch() async throws {
        let world = SealedWorld.sealing(receipt: false)
        let check = try await world.open()
        do { try await world.send(check); XCTFail("clear") } catch { XCTAssertEqual(error as? SealedAnswerError, .unclear) }
        XCTAssertEqual(world.sent("answer_secret_envelope").count, 1)
        XCTAssertTrue(world.sent("answer_secret_request").isEmpty, "no plain copy follows")
    }

    func testAConnectionThatChangedDuringThePromptGetsNothing() async throws {
        let world = SealedWorld.sealing()
        let check = try await world.open()
        let client = world.client, hub = world.hub
        client.secretSigner = FakeApprovalSigner(whileOpen: { client.lock.withLock { client.socketIDByEnv[hub] = "s-new" } })
        var wasSending = false
        do { try await world.send(check, willSend: { wasSending = true }); XCTFail("sent") } catch { XCTAssertTrue(error is SecretRouteMoved) }
        XCTAssertEqual(world.answers, 0)
        XCTAssertFalse(wasSending, "nothing left the phone, so the request can still be answered")
    }

    func testTheBytesAreOverwrittenBeforeThePromptAndOnEveryWayOut() async throws {
        let ticket = SealedAnswerTicket(offer: try FakeSealing().verify(SecretOfferFacts(
            offerJSON: #"{"meta":{"hostId":"n","threadId":"t","requestId":"r","kind":"secret"}}"#, threadID: "t", requestID: "r", kind: "secret",
            delivery: nil, origin: nil, nowMs: 0
        ), pinnedNodeID: "n"), deviceID: "d")
        for error in [nil, SecretApprovalError.cancelled, .refused] {
            let plain = try SealedSecretSender.plain(for: InboxSecretSubmission(value: sealedCanary), kind: .value)
            XCTAssertFalse(plain.isWiped)
            let sender = SealedSecretSender(signer: FakeApprovalSigner(error: error, whileOpen: { XCTAssertTrue(plain.isWiped, "the prompt is open") }))
            _ = try? await sender.envelope(plain, ticket: ticket)
            XCTAssertTrue(plain.isWiped)
            XCTAssertFalse("\(plain)".contains(sealedCanary) || String(reflecting: plain).contains(sealedCanary))
        }
    }

    func testTheRepliesOwnSavedItemsComeFirst() throws {
        func parse(_ fields: String) throws -> SecretIntake {
            try LiveGoatCoreClient.parseSecretIntake(#"{"secretIntake":{"routeTrust":{"kind":"direct_encrypted","targetMachine":"m"}\#(fields)}}"#)
        }
        let own = SecretVaultDetails(choices: [VaultChoiceItem(id: "old", name: "Old")], skip: .accountChoice)
        XCTAssertNil(try parse("").choices)
        XCTAssertEqual(own.replacingSaved(choices: try parse("").choices, skip: try parse("").skip), own, "no field, so the request's list stays")
        XCTAssertEqual(try parse(#","vaultChoices":[]"#).choices, [], "an empty list means none")
        let next = try parse(#","vaultChoices":[{"id":"new","name":"New"}],"vaultSkip":"no_secret""#)
        XCTAssertEqual(own.replacingSaved(choices: next.choices, skip: next.skip).choices.map(\.id), ["new"])
        XCTAssertEqual(next.skip, .noSecret)
        XCTAssertEqual(try parse(#","vaultChoices":[{"id":"new","name":"New"}],"vaultSkip":"sandbox_bypass""#).choices, [])
    }
}

/// The send button of a sealed route.
@MainActor
final class SealedSecretFlowTests: XCTestCase {
    private let sealed = SecretRouteState.sealed(SealedMachine(name: "Studio", nodeID: "macnode", hubID: "hub", hub: "Hub"))
    private let submission = InboxSecretSubmission(value: sealedCanary)

    @MainActor private final class Host {
        var state: SecretRouteState
        var sealedSends = 0, plainSends = 0, choiceSends = 0
        var error: (any Error)?
        var leaves = true
        let ledger = SecretSaveLedger()
        init(_ state: SecretRouteState) { self.state = state }

        func flow() throws -> SecretRequestFlow {
            let offer = try FakeSealing().verify(SecretOfferFacts(
                offerJSON: #"{"meta":{"hostId":"n","threadId":"t","requestId":"r","kind":"secret"}}"#, threadID: "t", requestID: "r", kind: "secret",
                delivery: nil, origin: nil, nowMs: 0
            ), pinnedNodeID: "n")
            return SecretRequestFlow(actions: SecretRequestActions(
                checkRoute: { SecretRouteCheck(state: self.state, pin: SecretRoutePin(environmentID: "hub", nodeID: "mac", socketID: "s"),
                                               ticket: self.state.isSealed ? SealedAnswerTicket(offer: offer, deviceID: "d") : nil) },
                answer: { submission, _ in if !submission.declined { self.plainSends += 1 } },
                answerChoice: { _, _ in self.choiceSends += 1 },
                create: { _, _, _, _ in .refused }, find: { _, _ in nil }, isStillOpen: { true },
                answerSealed: { _, _, _, willSend in
                    if self.leaves { willSend(); self.sealedSends += 1 }
                    if let error = self.error { throw error }
                }
            ), key: "k", ledger: ledger)
        }
    }

    func testASealedRouteSendsOneEnvelopeAndNothingElse() async throws {
        let host = Host(sealed)
        XCTAssertEqual([sealed.locksInput, sealed.isProtected, sealed.allowsPhoneVaultSave], [false, true, false])
        let sent = await (try host.flow()).send(submission, saveAs: "KEY", seen: sealed)
        XCTAssertTrue(sent)
        XCTAssertEqual([host.sealedSends, host.plainSends], [1, 0])
    }

    func testReferencesAreRefusedOnASealedRoute() async throws {
        let host = Host(sealed), flow = try host.flow()
        let chose = await flow.send(VaultChoiceItem(id: "sec_1", name: "Key"), seen: sealed)
        XCTAssertFalse(chose)
        XCTAssertEqual(flow.notice, .referenceRefused)
        let typed = await flow.send(InboxSecretSubmission(value: "op://Work/npm/token"), saveAs: nil, seen: sealed)
        XCTAssertFalse(typed)
        XCTAssertEqual(flow.notice, .referenceRefused)
        XCTAssertEqual([host.sealedSends, host.plainSends, host.choiceSends], [0, 0, 0])
    }

    func testAnUnclearAnswerIsNeverSentAgainAlsoNotPlain() async throws {
        let host = Host(sealed)
        host.error = SealedAnswerError.unclear
        let first = try host.flow()
        _ = await first.send(submission, saveAs: nil, seen: sealed)
        XCTAssertEqual(first.notice, .sealedUnclear)
        host.error = nil
        // The sheet is opened again, and the hub now shows a route without an offer that the person trusts.
        for state in [sealed, .hubUnconfirmed(hub: "Hub", id: "hub", trusted: true)] {
            host.state = state
            let again = try host.flow()
            let sent = await again.send(submission, saveAs: nil, seen: state)
            let chose = await again.send(VaultChoiceItem(id: "sec_1", name: "Key"), seen: state)
            XCTAssertFalse(sent || chose)
        }
        XCTAssertEqual([host.sealedSends, host.plainSends, host.choiceSends], [1, 0, 0])
        let declined = await (try host.flow()).decline()
        XCTAssertTrue(declined, "declining carries no value")
    }

    func testACancelledPromptKeepsTheRequestUsable() async throws {
        let host = Host(sealed), flow = try host.flow()
        host.leaves = false
        host.error = SealedAnswerError.cancelled
        _ = await flow.send(submission, saveAs: nil, seen: sealed)
        XCTAssertEqual(flow.notice, .approvalCancelled)
        host.leaves = true
        host.error = nil
        let sent = await flow.send(submission, saveAs: nil, seen: sealed)
        XCTAssertTrue(sent)
    }

    func testARouteThatIsNoLongerSealedStopsTheSend() async throws {
        let host = Host(.hubUnconfirmed(hub: "Hub", id: "hub", trusted: true)), flow = try host.flow()
        let sent = await flow.send(submission, saveAs: nil, seen: sealed)
        XCTAssertFalse(sent)
        XCTAssertEqual(flow.notice, .routeChanged)
        XCTAssertEqual([host.sealedSends, host.plainSends], [0, 0])
    }

    func testTheRequestsOwnReportDoesNotUnlockOrLoosenASealedRoute() async {
        let store = SecretRouteStore()
        guard case .sealed(let machine) = sealed else { return }
        let agreed = await store.check("a", details: SecretVaultDetails(route: SecretRouteTrust(tier: .hubForwardedSealed))) { .sealed(machine) }
        XCTAssertEqual(agreed, sealed)
        let stricter = await store.check("b", details: SecretVaultDetails(route: SecretRouteTrust(tier: .unverified))) { .sealed(machine) }
        XCTAssertTrue(stricter.locksInput)
    }

    func testNoticesAndNamesHaveBothLanguagesAndNoValue() {
        let ko = Locale(identifier: "ko_KR"), en = Locale(identifier: "en_US")
        for notice in [SecretFlowNotice.approvalCancelled, .ownerNotConfirmed, .notSealed, .referenceRefused, .sealedUnclear] {
            XCTAssertNotEqual(SecretVaultL10n.notice(notice, locale: ko), SecretVaultL10n.notice(notice, locale: en))
        }
        XCTAssertEqual(SecretVaultL10n.route(sealed, machine: "x", locale: en).badge, "Forwarded via Hub · sealed for Studio")
    }
}

final class SecretApprovalSignerTests: XCTestCase {
    private struct Owner: BiometricApprovalAuthorizer {
        let outcome: BiometricAuthorizationOutcome
        func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome { outcome }
    }

    func testTheRegisteredKeySignsOnlyAfterAYes() async throws {
        let key = KeychainQrApprovalSigningKeyProvider(backend: InMemoryKeychainForRealHub())
        let message = Data("message".utf8)
        let signer = OwnerCheckedApprovalSigner(key: key, owner: Owner(outcome: .authorized))
        let signature = try await signer.sign(message), signPub = try await signer.publicKey()
        XCTAssertEqual(signPub, try key.publicKeyRaw32(), "the key that pairing registered")
        XCTAssertTrue(try Curve25519.Signing.PublicKey(rawRepresentation: signPub).isValidSignature(signature, for: message))
        for (outcome, expected) in [(BiometricAuthorizationOutcome.cancelled, SecretApprovalError.cancelled), (.denied("x"), .refused), (.unavailable("x"), .refused)] {
            do {
                _ = try await OwnerCheckedApprovalSigner(key: key, owner: Owner(outcome: outcome)).sign(message)
                XCTFail("signed")
            } catch { XCTAssertEqual(error as? SecretApprovalError, expected) }
        }
    }
}
