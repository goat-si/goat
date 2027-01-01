import XCTest
@testable import GoatMobileiOSCore

final class SecretVaultContractTests: XCTestCase {
    private func json(_ text: String) throws -> [String: Any] {
        try XCTUnwrap(JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
    }

    private func route(_ body: String) throws -> SecretVaultDetails {
        try XCTUnwrap(SecretVaultDetails.parse(json(#"{"kind":"secret","routeTrust":\#(body)}"#)))
    }

    func testOlderHostHasNoVaultFieldsAndStaysUsable() throws {
        XCTAssertNil(SecretVaultDetails.parse(try json(#"{"kind":"secret","label":"npm token","reason":"Publish"}"#)))
        XCTAssertNil(SecretVaultDetails.parse(nil))
        XCTAssertFalse(SecretVaultDetails(route: nil).locksInput || SecretRouteState.notReported.locksInput)
    }

    func testEveryRouteKindMapsToItsTierAndLock() throws {
        let cases: [(String, SecretRouteTrustTier, Bool)] = [
            (#"{"kind":"local"}"#, .local, false),
            (#"{"kind":"direct_encrypted"}"#, .directEncrypted, false),
            (#"{"kind":"pen_relay_sealed","penLockEnabled":true}"#, .penRelaySealed, false),
            (#"{"kind":"pen_relay_sealed","penLockEnabled":false}"#, .unverified, true),
            (#"{"kind":"pen_relay_sealed"}"#, .unverified, true),
            (#"{"kind":"pen_relay_sealed","penLockEnabled":1}"#, .unverified, true),
            (#"{"kind":"hub_forwarded_sealed","penLockEnabled":true}"#, .hubForwardedSealed, false),
            (#"{"kind":"hub_forwarded_sealed"}"#, .unverified, true),
            (#"{"kind":"hub_web_relayed"}"#, .hubWebRelayed, false),
            (#"{"kind":"direct_unpinned_sas"}"#, .directUnpinnedSas, true),
            (#"{"kind":"unverified"}"#, .unverified, true),
            (#"{"kind":"something_new"}"#, .unverified, true),
            (#"{"kind":"direct_encrypted","penLockRequired":true}"#, .unverified, true),
            (#"{}"#, .unverified, true),
            (#""local""#, .unverified, true),
        ]
        for (body, tier, locked) in cases {
            let details = try route(body)
            XCTAssertEqual(details.route?.tier, tier, body)
            XCTAssertEqual(details.locksInput, locked, body)
        }
        XCTAssertNil(SecretVaultDetails.parse(try json(#"{"kind":"secret","routeTrust":null}"#)))
    }

    func testChoicesKeepOnlyValidReferences() throws {
        let details = try XCTUnwrap(SecretVaultDetails.parse(json(#"""
        {"kind":"login","vaultSkip":"account_choice","vaultChoices":[
          {"id":"sec_1","name":"GitHub","origin":"https://github.com","username":"jun"},
          {"id":"op://Work/GitHub/password","name":"Work","provider":"1password"},
          {"id":"sec_1","name":"Duplicate"},
          {"id":"two\nlines","name":"Bad id"},
          {"id":"sec_2","name":"Bad provider","provider":"-x"},
          {"id":"sec_3"}, {"id":"sec_4","name":"Damaged provider","provider":7}, {"id":"sec_5","name":"No provider","provider":null}, 7]}
        """#)))
        XCTAssertEqual(details.choices.map(\.id), ["sec_1", "op://Work/GitHub/password"])
        XCTAssertEqual(details.choices.map(\.provider), ["local_vault", "1password"])
        XCTAssertEqual(details.skip, .accountChoice)
        XCTAssertEqual(details.fieldKind, .login)
    }

    func testUnknownSkipIsIgnoredAndCardsGetNoChoices() throws {
        let details = try XCTUnwrap(SecretVaultDetails.parse(json(#"{"kind":"card","vaultSkip":"new_reason","phoneVaultCreate":true,"vaultChoices":[{"id":"a","name":"A"}]}"#)))
        XCTAssertNil(details.skip)
        XCTAssertTrue(details.choices.isEmpty)
        XCTAssertFalse(details.allowsPhoneVaultSave)
        let bypass = try XCTUnwrap(SecretVaultDetails.parse(json(#"{"kind":"login","vaultSkip":"sandbox_bypass","vaultChoices":[{"id":"a","name":"A"}]}"#)))
        XCTAssertEqual(bypass.skip, .sandboxBypass)
        XCTAssertTrue(bypass.choices.isEmpty)
    }

    func testDirectionControlsCannotDisguiseALabel() throws {
        let details = try XCTUnwrap(SecretVaultDetails.parse(["vaultChoices": [["id": "a", "name": "bank\u{202E}moc.live"]]]))
        XCTAssertEqual(details.choices.first?.name, "bankmoc.live")
    }

    func testPhoneVaultSaveNeedsAnExplicitTrueOnASingleValue() throws {
        XCTAssertTrue(try XCTUnwrap(SecretVaultDetails.parse(json(#"{"kind":"secret","phoneVaultCreate":true}"#))).allowsPhoneVaultSave)
        for body in [#"{"kind":"login","phoneVaultCreate":true}"#, #"{"kind":"code","phoneVaultCreate":true}"#,
                     #"{"kind":"secret","phoneVaultCreate":1}"#, #"{"kind":"secret","phoneVaultCreate":"true"}"#] {
            XCTAssertFalse(try XCTUnwrap(SecretVaultDetails.parse(json(body))).allowsPhoneVaultSave, body)
        }
    }

    func testPreviewAcceptsOnlySmallInlineImages() throws {
        XCTAssertNotNil(SecretVaultDetails.parse(["previewImageDataUrl": "data:image/png;base64,iVBORw0KGgo="])?.previewImageData)
        for url in ["https://example.com/a.png", "data:image/svg+xml;base64,AAAA", "data:text/html;base64,AAAA",
                    "data:image/png;base64," + String(repeating: "A", count: SecretVaultDetails.maxPreviewCharacters)] {
            XCTAssertNil(SecretVaultDetails.parse(["previewImageDataUrl": url])?.previewImageDataURL)
        }
    }

    func testCardProjectionCarriesVaultFieldsThroughUpdates() throws {
        let opened = try json(#"{"kind":"secret","requestId":"r1","secret":{"kind":"secret","label":"Key","reason":"","vaultChoices":[{"id":"sec_1","name":"Key"}]}}"#)
        let card = try XCTUnwrap(LiveGoatCoreClientProjections.parseSecretRequestCard(opened, typeTag: "request.opened"))
        XCTAssertEqual(card.vault?.choices.map(\.id), ["sec_1"])
        XCTAssertEqual(card.resolved("Saved").vault, card.vault)
        var messages: [ThreadMessageItem] = []
        LiveGoatCoreClientProjections.attachSecretRequest(card, createdAt: nil, updatedAt: nil, into: &messages)
        let update = ThreadSecretRequestCard(decisionID: "r1", label: "Key")
        LiveGoatCoreClientProjections.attachSecretRequest(update, createdAt: nil, updatedAt: nil, into: &messages)
        XCTAssertEqual(messages.first?.secretRequest?.vault?.choices.map(\.id), ["sec_1"])
    }

    func testAnUpdateKeepsTheKindAndNeverBringsChoicesBack() throws {
        let opened = try json(#"{"kind":"secret","requestId":"r1","secret":{"kind":"login","label":"Key","reason":"","siteOrigin":"https://a.example","vaultChoices":[{"id":"sec_1","name":"Key"}]}}"#)
        let item = try json(#"{"type":"secret_request","requestId":"r1","label":"Key","vaultSkip":"sandbox_bypass"}"#)
        var messages: [ThreadMessageItem] = []
        for (entry, tag) in [(opened, "request.opened"), (item, "secret_request")] {
            let card = try XCTUnwrap(LiveGoatCoreClientProjections.parseSecretRequestCard(entry, typeTag: tag))
            LiveGoatCoreClientProjections.attachSecretRequest(card, createdAt: nil, updatedAt: nil, into: &messages)
        }
        let merged = try XCTUnwrap(messages.first?.secretRequest)
        XCTAssertEqual(merged.requestKind, .login)
        XCTAssertEqual(merged.fieldKind, .login)
        XCTAssertEqual(merged.siteOrigin, "https://a.example")
        XCTAssertEqual(merged.vault?.skip, .sandboxBypass)
        XCTAssertEqual(merged.vault?.choices, [])
    }

    func testTwoDifferentSiteAddressesLockTheRequest() async throws {
        let same = SecretVaultDetails.parse(["kind": "login", "siteOrigin": "https://GitHub.com", "origin": "https://github.com:443/"])
        XCTAssertEqual(same?.origins, ["https://github.com"])
        let different = SecretVaultDetails.parse(["kind": "login", "siteOrigin": "https://github.com", "origin": "https://github.com.evil.example"])
        XCTAssertEqual(different?.origins.count, 2)
        XCTAssertNotEqual(SecretVaultDetails.canonicalOrigin("http://github.com"), SecretVaultDetails.canonicalOrigin("https://github.com"))
        let intake = try LiveGoatCoreClient.parseSecretIntake(#"{"secretIntake":{"routeTrust":{"kind":"direct_encrypted","targetMachine":"mac"},"offer":{"meta":{"hostId":"n1","canonicalOrigin":"https://github.com"}}}}"#)
        XCTAssertEqual(intake.origin, "https://github.com")
        let store = await SecretRouteStore()
        let agreed = await store.check("same", details: same) { .intake(intake) }
        XCTAssertEqual(agreed, .reported(intake))
        let conflict = await store.check("conflict", details: different) { .notReported }
        XCTAssertEqual(conflict, .originMismatch)
        XCTAssertTrue(conflict.locksInput)
        let other = SecretVaultDetails.parse(["kind": "login", "siteOrigin": "https://other.example"])
        let offered = await store.check("offer", details: other) { .intake(intake) }
        XCTAssertEqual(offered, .originMismatch)
        let viaHub = SecretIntakeCapability.reply(intake, viaHub: true, hub: "hub", hubID: "h")
        let hubOffered = await store.check("hub-offer", details: other) { viaHub }
        XCTAssertEqual(hubOffered, .originMismatch, "trusting a hub does not settle two different sites")
        let failed = await store.check("failed", details: same) { throw GoatCoreError.transportBackpressure }
        XCTAssertEqual(failed, .failed)
    }

    func testSavedCardsAreTheOnesOfTheSiteThatCanBeToldApart() throws {
        let start = String(repeating: "Work Visa ", count: 8), site = "https://shop.example"
        func offered(_ names: [String], origin: String? = "https://shop.example") throws -> SavedCards {
            let choices = names.enumerated().map { ["id": "sec_\($0)", "name": $1, "origin": site] }
                + [["id": "op", "name": "Other vault", "origin": site, "provider": "1password"], ["id": "b", "name": "Other site", "origin": "https://b.example"], ["id": "c", "name": "No site"]]
            let raw = LiveGoatCoreClientProjections.encodeJSON(["secretIntake": ["routeTrust": ["kind": "local"], "offer": ["meta": ["kind": "card"]], "vaultChoices": choices]])
            return SavedCards(try LiveGoatCoreClient.parseSecretIntake(raw).choices, origin: origin)
        }
        let long = try offered([start + "1234", start + "5678"])
        XCTAssertEqual(long.items.map(\.name), [start + "1234", start + "5678"])
        XCTAssertFalse(long.lookAlike)
        let alike = try offered(["Work Visa", "Home  Visa", "Home Ｖisa", "Travel", "Travel\u{FE0E}", "업무 카드", "업무 카드\u{2800}", "\u{3164}", "\u{2800}", String(repeating: "x", count: 129)])
        XCTAssertEqual(alike.items.map(\.name), ["Work Visa"])
        XCTAssertTrue(alike.lookAlike)
        XCTAssertEqual(try offered(["Work Visa"], origin: nil), SavedCards())
    }

    func testChoiceAnswerIsAReferenceWithoutAnyValue() throws {
        let wire = LiveGoatCoreClient.encodeVaultReferenceAnswer(VaultChoiceItem(id: "sec_1", name: "Key", username: "jun"))
        XCTAssertEqual(wire as NSDictionary, ["type": "reference", "reference": ["provider": "local_vault", "reference": "sec_1"]] as NSDictionary)
    }

    func testIntakeReplyIsReadAndABrokenOneIsNotAnOlderHost() throws {
        let intake = try LiveGoatCoreClient.parseSecretIntake(
            #"{"secretIntake":{"routeTrust":{"kind":"hub_forwarded_sealed","penLockEnabled":true,"targetMachine":"mac","fileTtlSeconds":3600},"phoneVaultCreate":true}}"#
        )
        XCTAssertEqual(intake.route.tier, .hubForwardedSealed)
        XCTAssertEqual(intake.route.targetMachine, "mac")
        XCTAssertTrue(intake.allowsPhoneVaultSave)
        XCTAssertEqual(intake.fileTtlSeconds, 3600)
        XCTAssertEqual(try LiveGoatCoreClient.parseSecretIntake(#"{"secretIntake":{}}"#).route.tier, .unverified)
        XCTAssertThrowsError(try LiveGoatCoreClient.parseSecretIntake("{}"))
        XCTAssertThrowsError(try LiveGoatCoreClient.parseSecretIntake(nil))
    }
}
