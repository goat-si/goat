import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class SecretRequestFlowTests: XCTestCase {
    /// Suspends a call until the test lets it go.
    @MainActor private final class Gate {
        private var waiter: CheckedContinuation<Void, Never>?
        private var arrival: CheckedContinuation<Void, Never>?
        private var arrived = false

        func pass() async {
            arrived = true
            arrival?.resume()
            arrival = nil
            await withCheckedContinuation { waiter = $0 }
        }
        func waitForArrival() async { if !arrived { await withCheckedContinuation { arrival = $0 } } }
        func open() { waiter?.resume(); waiter = nil }
    }

    @MainActor private final class Host {
        var route: SecretRouteState
        var isOpen = true
        var answers: [InboxSecretSubmission] = []
        var choices: [VaultChoiceItem] = []
        var cards = SavedCards(), codes: [String] = [], isOutdated = false, isPicked = true
        var confirm: () -> BiometricAuthorizationOutcome = { .authorized }
        var created: [String] = []
        var createResults: [VaultSaveResult]
        var found: (id: String, name: String)?
        var finds = 0
        var answerError: (any Error)?
        var routeGate: Gate?
        var answerGate: Gate?
        var createGate: Gate?

        let ledger = SecretSaveLedger()
        var pin: SecretRoutePin?
        var usedPins: [SecretRoutePin?] = []

        init(_ route: SecretRouteState = .notReported, creates: [VaultSaveResult] = []) { (self.route, createResults) = (route, creates) }

        func flow() -> SecretRequestFlow {
            SecretRequestFlow(actions: SecretRequestActions(
                checkRoute: { await self.routeGate?.pass(); return SecretRouteCheck(state: self.route, pin: self.pin, cards: self.cards, isOutdated: self.isOutdated) },
                answer: {
                    self.usedPins.append($1)
                    await self.answerGate?.pass()
                    if let error = self.answerError { throw error }
                    self.answers.append($0)
                },
                answerChoice: { self.usedPins.append($1); if let error = self.answerError { throw error }; self.choices.append($0) },
                create: { name, _, _, pin in
                    self.usedPins.append(pin)
                    self.created.append(name)
                    await self.createGate?.pass()
                    return self.createResults.isEmpty ? .refused : self.createResults.removeFirst()
                },
                find: { _, _ in self.finds += 1; return self.found },
                isStillOpen: { self.isOpen },
                confirmCard: { _ in self.confirm() },
                answerCard: { self.codes.append("\($0.id) \($1) \($2.socketID ?? "")") }
            ), key: "r", ledger: ledger)
        }
    }

    private let submission = InboxSecretSubmission(value: "typed")

    private func reported(_ tier: SecretRouteTrustTier, save: Bool = false, machine: String = "mac") -> SecretRouteState {
        .reported(SecretIntake(route: SecretRouteTrust(tier: tier, targetMachine: machine), allowsPhoneVaultSave: save, fileTtlSeconds: nil))
    }

    func testTheDockCardStaysCompact() throws {
        let choices = (1...3).map { VaultChoiceItem(id: "sec_\($0)", name: "npm \($0)", username: "release-bot") }
        let card = ThreadSecretRequestCard(
            decisionID: "r", label: "npm sign-in", requestKind: .login, siteOrigin: "https://www.npmjs.com",
            vault: SecretVaultDetails(fieldKind: .login, choices: choices)
        )
        let view = SecretRequestDockCard(
            card: card, route: reported(.penRelaySealed), machine: "mac", isBusy: false,
            onChoice: { _ in }, onReview: {}, onDecline: {}, onTakeOver: {}
        )
        let image = try XCTUnwrap(ImageRenderer(content: view.frame(width: 370)).cgImage)
        XCTAssertGreaterThan(image.height, 120)
        XCTAssertLessThanOrEqual(CGFloat(image.height), SecretRequestDockCard.maxHeight)
    }

    /// An older host, and one that does not allow a save.
    func testSendsOnceWithoutASaveTheHostDoesNotAllow() async {
        let cases: [(SecretRouteState, String?)] = [(.notReported, nil), (reported(.local), "KEY")]
        for (route, name) in cases {
            let host = Host(route)
            let sent = await host.flow().send(submission, saveAs: name, seen: route)
            XCTAssertTrue(sent)
            XCTAssertEqual(host.answers, [submission])
            XCTAssertTrue(host.created.isEmpty)
        }
    }

    func testLockedRoutesSendNothingButCanBeDeclined() async {
        for state in [SecretRouteState.checking, .failed, reported(.unverified), reported(.directUnpinnedSas)] {
            let host = Host(state), flow = host.flow()
            let sent = await flow.send(submission, saveAs: nil, seen: state)
            let chose = await flow.send(VaultChoiceItem(id: "a", name: "A"), seen: state)
            XCTAssertFalse(sent || chose)
            XCTAssertEqual(flow.notice, .routeLocked)
            XCTAssertTrue(host.answers.isEmpty && host.choices.isEmpty)
            let declined = await flow.decline()
            XCTAssertTrue(declined)
            XCTAssertEqual(host.answers, [InboxSecretSubmission(declined: true)])
        }
    }

    func testAChangedRouteOrMachineStopsTheSend() async {
        for next in [reported(.hubWebRelayed), reported(.penRelaySealed, machine: "other"), .failed, .notReported] {
            let host = Host(next), flow = host.flow()
            let sent = await flow.send(submission, saveAs: nil, seen: reported(.penRelaySealed))
            XCTAssertFalse(sent)
            XCTAssertEqual(flow.notice, .routeChanged)
            XCTAssertTrue(host.answers.isEmpty)
        }
    }

    func testARequestClosedDuringTheCheckGetsNoAnswer() async {
        let host = Host(), gate = Gate(), flow = host.flow()
        host.routeGate = gate
        let send = Task { await flow.send(submission, saveAs: nil, seen: .notReported) }
        await gate.waitForArrival()
        host.isOpen = false
        gate.open()
        let sent = await send.value
        XCTAssertFalse(sent)
        XCTAssertEqual(flow.notice, .answeredElsewhere)
        XCTAssertTrue(host.answers.isEmpty)
    }

    /// The thread shows the request closed before the answer returns. Only an end that no answer from here caused is reported.
    func testAnEndDuringAnAnswerWaitsForItsOutcome() async {
        for isDeclined in [true, false] {
            for error in [nil, LiveStructuredRPCError(reason: "already_answered", message: "closed")] {
                let host = Host(), gate = Gate()
                host.answerGate = gate
                host.answerError = error
                let flow = host.flow()
                var reports = 0
                let answer = Task { isDeclined ? await flow.decline() : await flow.send(submission, saveAs: nil, seen: .notReported) }
                await gate.waitForArrival()
                host.isOpen = false
                // The sheet that sent it is gone, and another one is open.
                flow.close()
                host.ledger.requestEnded("r") { reports += 1 }
                XCTAssertEqual(reports, 0, "too early to tell")
                gate.open()
                let wentThrough = await answer.value
                XCTAssertEqual(wentThrough, error == nil)
                XCTAssertEqual(reports, error == nil ? 0 : 1)
            }
        }
    }

    func testAnEndIsReportedOnlyWithoutAnAnswerFromHere() async {
        let host = Host()
        var reports = 0
        host.ledger.requestEnded("r") { reports += 1 }
        XCTAssertEqual(reports, 1, "it ended elsewhere")
        let declined = await host.flow().decline()
        XCTAssertTrue(declined)
        host.ledger.requestEnded("r") { reports += 1 }
        XCTAssertEqual(reports, 1)
        host.ledger.requestEnded("other") { reports += 1 }
        XCTAssertEqual(reports, 2, "an answer counts for its own request only")
    }

    /// The sheet was closed while its answer was running, and the one opened after it tries too.
    func testAnEndWaitsForEveryAnswerOfTheRequest() async {
        for firstGoesThrough in [true, false] {
            let host = Host(), firstGate = Gate(), secondGate = Gate()
            let refusal = LiveStructuredRPCError(reason: "already_answered", message: "closed")
            var reports = 0
            host.answerGate = firstGate
            let first = Task { await host.flow().decline() }
            await firstGate.waitForArrival()
            host.answerGate = secondGate
            let second = Task { await host.flow().decline() }
            await secondGate.waitForArrival()
            host.isOpen = false
            host.ledger.requestEnded("r") { reports += 1 }
            host.answerError = firstGoesThrough ? nil : refusal
            firstGate.open()
            _ = await first.value
            XCTAssertEqual(reports, 0, "the second answer is still on its way")
            host.answerError = refusal
            secondGate.open()
            _ = await second.value
            XCTAssertEqual(reports, firstGoesThrough ? 0 : 1)
        }
    }

    /// Saving comes before the answer. Nothing follows it once the sheet is gone or the request ended.
    func testAnInterruptedSaveNeverAnswers() async {
        for isDismissed in [true, false] {
            let host = Host(reported(.local, save: true), creates: [.saved(id: "sec_1", name: "KEY")]), gate = Gate(), flow = host.flow()
            host.createGate = gate
            var reports = 0
            let send = Task { await flow.send(submission, saveAs: "KEY", seen: host.route) }
            await gate.waitForArrival()
            if isDismissed { flow.close() } else {
                host.isOpen = false
                host.ledger.requestEnded("r") { reports += 1 }
                XCTAssertEqual(reports, 0)
            }
            gate.open()
            let sent = await send.value
            XCTAssertFalse(sent)
            XCTAssertEqual(flow.saveState, .saved(name: "KEY"))
            XCTAssertEqual(reports, isDismissed ? 0 : 1, "that end got no answer from here")
            XCTAssertTrue(host.answers.isEmpty)
        }
    }

    func testAFailedAnswerAfterASaveDoesNotSaveTwice() async {
        let host = Host(reported(.local, save: true), creates: [.saved(id: "sec_1", name: "KEY")]), flow = host.flow()
        host.answerError = GoatCoreError.transportBackpressure
        let first = await flow.send(submission, saveAs: "KEY", seen: host.route)
        XCTAssertFalse(first)
        XCTAssertEqual(flow.notice, .sendFailed)
        host.answerError = nil
        let second = await flow.send(submission, saveAs: "KEY", seen: host.route)
        XCTAssertTrue(second)
        XCTAssertEqual(host.created, ["KEY"])
        XCTAssertEqual(host.answers.count, 1)
    }

    func testACorrectedValueIsNotTakenForTheSavedOne() async {
        let host = Host(reported(.directEncrypted, save: true), creates: [.saved(id: "sec_1", name: "KEY")])
        host.answerError = GoatCoreError.transportBackpressure
        _ = await host.flow().send(submission, saveAs: "KEY", seen: host.route)
        host.answerError = nil
        let corrected = InboxSecretSubmission(value: "corrected"), flow = host.flow()
        let stopped = await flow.send(corrected, saveAs: "KEY", seen: host.route)
        XCTAssertFalse(stopped)
        XCTAssertEqual(flow.notice, .savedEarlierValue(name: "KEY"))
        XCTAssertTrue(host.answers.isEmpty)
        let sent = await flow.send(corrected, saveAs: nil, seen: host.route)
        XCTAssertTrue(sent)
        XCTAssertEqual(host.created, ["KEY"])
    }

    func testAnUncertainSaveIsNeverCreatedAgain() async {
        let host = Host(reported(.local, save: true), creates: [.uncertain]), flow = host.flow()
        _ = await flow.send(submission, saveAs: "KEY", seen: host.route)
        XCTAssertEqual(flow.notice, .saveUncertain)
        // The list is empty although the first create is still running on the host.
        _ = await flow.send(submission, saveAs: "KEY", seen: host.route)
        XCTAssertEqual(flow.notice, .saveUncertain)
        XCTAssertTrue(host.answers.isEmpty)
        host.found = ("sec_1", "KEY")
        let sent = await flow.send(submission, saveAs: "KEY", seen: host.route)
        XCTAssertTrue(sent)
        XCTAssertEqual(host.created, ["KEY"])
        XCTAssertEqual(host.finds, 2)
    }

    func testReopeningTheSheetNeverSavesTwice() async {
        let host = Host(reported(.directEncrypted, save: true), creates: [.uncertain]), gate = Gate(), first = host.flow()
        host.createGate = gate
        let send = Task { await first.send(submission, saveAs: "KEY", seen: host.route) }
        await gate.waitForArrival()
        first.close()
        let second = host.flow()
        _ = await second.send(submission, saveAs: "KEY", seen: host.route)
        XCTAssertEqual(second.notice, .saveUncertain, "the first save is still running")
        gate.open()
        _ = await send.value
        _ = await second.send(submission, saveAs: "KEY", seen: host.route)
        XCTAssertEqual(host.created, ["KEY"])
        XCTAssertTrue(host.answers.isEmpty)
    }

    func testEveryCallUsesTheConnectionThatWasChecked() async {
        let host = Host(reported(.directEncrypted, save: true), creates: [.saved(id: "sec_1", name: "KEY")])
        host.pin = SecretRoutePin(environmentID: "hub-a", nodeID: "mac", socketID: "s1")
        let sent = await host.flow().send(submission, saveAs: "KEY", seen: host.route)
        XCTAssertTrue(sent)
        XCTAssertEqual(host.usedPins, [host.pin, host.pin])
        host.answerError = SecretRouteMoved()
        let flow = host.flow()
        let moved = await flow.send(submission, saveAs: nil, seen: host.route)
        XCTAssertFalse(moved)
        XCTAssertEqual(flow.notice, .routeChanged)
    }

    func testARefusedSaveOffersSendOnce() async {
        let host = Host(reported(.local, save: true), creates: [.nameTaken, .refused]), flow = host.flow()
        _ = await flow.send(submission, saveAs: "KEY", seen: host.route)
        XCTAssertEqual(host.created, ["KEY", "KEY_2"])
        XCTAssertEqual(flow.notice, .saveRefused)
        let sent = await flow.send(submission, saveAs: nil, seen: host.route)
        XCTAssertTrue(sent)
    }

    /// Everything is checked again after the question, because it can stay open for long.
    func testASavedCardGoesOutOnlyAsThePersonConfirmedIt() async {
        let site = "https://shop.example", start = String(repeating: "Work Visa ", count: 8)
        func cards(_ names: String...) -> SavedCards { SavedCards(names.enumerated().map { VaultChoiceItem(id: "sec_\($0)", name: $1, origin: site) }, origin: site) }
        let direct = reported(.directEncrypted), offered = cards(start + "1234", start + "5678"), card = offered.items[0]
        let changes: [(SecretFlowNotice?, (Host) -> BiometricAuthorizationOutcome)] = [
            (nil, { $0.pin = SecretRoutePin(environmentID: "mac", nodeID: "n", socketID: "s2"); return .authorized }),
            (.approvalCancelled, { _ in .cancelled }), (.ownerNotConfirmed, { _ in .unavailable("") }), (.ownerNotConfirmed, { _ in .denied("") }),
            (.cardGone, { $0.cards = SavedCards(); return .authorized }), (.cardGone, { $0.cards = cards(start + "1235", start + "5678"); return .authorized }),
            (.cardGone, { $0.cards = cards(start + "1234", start + " 1234"); return .authorized }),
            (.routeChanged, { $0.route = .hubUnconfirmed(hub: "Hub", id: "h", trusted: true); return .authorized }),
            (.answeredElsewhere, { $0.isOpen = false; return .authorized }), (.routeChanged, { $0.isOutdated = true; return .authorized }),
            (.cardGone, { $0.isPicked = false; return .authorized }),
        ]
        // Each change comes during the question, and then before the first check too.
        for isEarly in [false, true] {
            for (notice, change) in changes {
                let host = Host(direct), flow = host.flow()
                (host.cards, host.pin) = (offered, SecretRoutePin(environmentID: "mac", nodeID: "n", socketID: "s1"))
                if isEarly { _ = change(host) }
                host.confirm = { [unowned host] in
                    XCTAssertFalse(isEarly && [SecretFlowNotice?.some(.cardGone), .some(.routeChanged), .some(.answeredElsewhere)].contains(notice), "there is nothing left to ask")
                    return change(host)
                }
                let sent = await flow.send(card: card, code: "123", seen: direct, isStillPicked: { host.isPicked })
                XCTAssertEqual(flow.notice, notice)
                XCTAssertEqual([sent ? "sent" : "kept"] + host.codes, notice == nil ? ["sent", "sec_0 123 s2"] : ["kept"])
            }
        }
        var form = SecretRequestForm(card: ["number": "4000000000000000", "cvc": "123"])
        form.pickCard(card)
        XCTAssertFalse(form.isComplete(.card), "a code belongs to one card")
        form.card["cvc"] = "123"
        XCTAssertTrue(form.isComplete(.card))
        let entry = form
        form.pickCard(VaultChoiceItem(id: card.id, name: "Renamed", origin: site))
        XCTAssertTrue(form.card.isEmpty)
        form.pickCard(card)
        form.card = entry.card
        XCTAssertNotEqual(form, entry, "the same card and code, but another pick")
    }

    func testRouteStoreTellsAnOlderHostFromAFailedCheck() async {
        let store = SecretRouteStore()
        let older = await store.check("k", details: nil) { nil }
        XCTAssertEqual(older, .notReported)
        let failed = await store.check("k", details: nil) { throw GoatCoreError.transportBackpressure }
        XCTAssertEqual([failed, store.state("k")], [.failed, .failed])
        let hub = await store.check("h", details: nil) { .hubUnconfirmed(hub: "office", id: "a") }
        XCTAssertTrue(hub.locksInput)
        store.trustHub("h")
        let trusted = await store.check("h", details: nil) { .hubUnconfirmed(hub: "office", id: "a") }
        XCTAssertFalse(trusted.locksInput)
        XCTAssertEqual(store.state("h"), trusted)
        let other = await store.check("h", details: nil) { .hubUnconfirmed(hub: "office", id: "b") }
        XCTAssertTrue(other.locksInput && other != trusted, "trust in one hub says nothing about another one of the same name")
        // A hub that shows another machine's request as its own looks like a direct connection.
        for (key, tier) in [("s1", SecretRouteTrustTier.hubForwardedSealed), ("s2", .hubWebRelayed)] {
            let intake = SecretIntake(route: SecretRouteTrust(tier: tier, targetMachine: "mac"), allowsPhoneVaultSave: true, fileTtlSeconds: nil)
            for reply in [SecretIntakeReply.intake(intake), SecretIntakeCapability.reply(intake, viaHub: false, hub: nil, hubID: "h")] {
                let state = await store.check(key, details: nil) { reply }
                XCTAssertTrue(state.locksInput && !state.isProtected, key)
            }
            let fromRequest = await store.check(key, details: SecretVaultDetails(route: intake.route)) { .notReported }
            XCTAssertTrue(fromRequest.locksInput, key)
        }
        let direct = SecretIntakeReply.intake(SecretIntake(route: SecretRouteTrust(tier: .directEncrypted), allowsPhoneVaultSave: true, fileTtlSeconds: nil))
        for (tier, reply, isLocked) in [
            (SecretRouteTrustTier.hubForwardedSealed, direct, true), (.unverified, direct, true), (.directUnpinnedSas, direct, true),
            (.hubWebRelayed, direct, true), (.penRelaySealed, direct, false), (.unverified, .hubUnconfirmed(hub: "office", id: "a"), true),
        ] {
            store.trustHub("m")
            let mixed = await store.check("m", details: SecretVaultDetails(route: SecretRouteTrust(tier: tier))) { reply }
            XCTAssertEqual(mixed.locksInput, isLocked, "the request itself says \(tier)")
            store.forget("m")
        }
        func relayed(_ hub: String) -> SecretIntakeReply {
            .intake(SecretIntake(route: SecretRouteTrust(tier: .hubWebRelayed, hubName: hub), allowsPhoneVaultSave: false, fileTtlSeconds: nil))
        }
        _ = await store.check("n", details: nil) { relayed("A") }
        store.trustHub("n")
        let sameHub = await store.check("n", details: nil) { relayed("A") }, otherHub = await store.check("n", details: nil) { relayed("B") }
        XCTAssertFalse(sameHub.locksInput)
        XCTAssertTrue(otherHub.locksInput)
        store.trustHub("s2")
        XCTAssertEqual(store.state("s2")?.locksInput, false)
        let local = await store.check("l", details: nil) {
            .intake(SecretIntake(route: SecretRouteTrust(tier: .local), allowsPhoneVaultSave: true, fileTtlSeconds: nil))
        }
        XCTAssertEqual(local, .notReported, "a value typed on a phone never stays on the computer")
        let own = await store.check("k", details: SecretVaultDetails(route: SecretRouteTrust(tier: .unverified))) { .notReported }
        XCTAssertTrue(own.locksInput)
    }
}
