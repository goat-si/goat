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
        var route = SecretRouteState.notReported
        var isOpen = true
        var answers: [InboxSecretSubmission] = []
        var choices: [VaultChoiceItem] = []
        var created: [String] = []
        var createResults: [VaultSaveResult] = []
        var found: (id: String, name: String)?
        var finds = 0
        var answerError: (any Error)?
        var routeGate: Gate?
        var createGate: Gate?

        func flow() -> SecretRequestFlow {
            SecretRequestFlow(actions: SecretRequestActions(
                checkRoute: { await self.routeGate?.pass(); return self.route },
                answer: { if let error = self.answerError { throw error }; self.answers.append($0) },
                answerChoice: { if let error = self.answerError { throw error }; self.choices.append($0) },
                create: { name, _, _ in
                    self.created.append(name)
                    await self.createGate?.pass()
                    return self.createResults.isEmpty ? .refused : self.createResults.removeFirst()
                },
                find: { _ in self.finds += 1; return self.found },
                isStillOpen: { self.isOpen }
            ))
        }
    }

    private let submission = InboxSecretSubmission(value: "typed")

    private func reported(_ tier: SecretRouteTrustTier, save: Bool = false, machine: String = "mac") -> SecretRouteState {
        .reported(SecretIntake(route: SecretRouteTrust(tier: tier, targetMachine: machine), allowsPhoneVaultSave: save, fileTtlSeconds: nil))
    }

    func testSendsOnceOnAnOlderHost() async {
        let host = Host()
        let sent = await host.flow().send(submission, saveAs: nil, seen: .notReported)
        XCTAssertTrue(sent)
        XCTAssertEqual(host.answers, [submission])
        XCTAssertTrue(host.created.isEmpty)
    }

    func testLockedRoutesSendNothingButCanBeDeclined() async {
        for state in [SecretRouteState.checking, .failed, reported(.unverified), reported(.directUnpinnedSas)] {
            let host = Host()
            host.route = state
            let flow = host.flow()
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
            let host = Host()
            host.route = next
            let flow = host.flow()
            let sent = await flow.send(submission, saveAs: nil, seen: reported(.penRelaySealed))
            XCTAssertFalse(sent)
            XCTAssertEqual(flow.notice, .routeChanged)
            XCTAssertTrue(host.answers.isEmpty)
        }
    }

    func testARequestClosedDuringTheCheckGetsNoAnswer() async {
        let host = Host()
        let gate = Gate()
        host.routeGate = gate
        let flow = host.flow()
        let send = Task { await flow.send(submission, saveAs: nil, seen: .notReported) }
        await gate.waitForArrival()
        host.isOpen = false
        gate.open()
        let sent = await send.value
        XCTAssertFalse(sent)
        XCTAssertEqual(flow.notice, .answeredElsewhere)
        XCTAssertTrue(host.answers.isEmpty)
    }

    func testDismissalDuringASaveNeverAnswers() async {
        let host = Host()
        let gate = Gate()
        host.createGate = gate
        host.route = reported(.local, save: true)
        host.createResults = [.saved(id: "sec_1", name: "KEY")]
        let flow = host.flow()
        let send = Task { await flow.send(submission, saveAs: "KEY", seen: host.route) }
        await gate.waitForArrival()
        flow.close()
        gate.open()
        let sent = await send.value
        XCTAssertFalse(sent)
        XCTAssertEqual(flow.saveState, .saved(name: "KEY"))
        XCTAssertTrue(host.answers.isEmpty)
    }

    func testAFailedAnswerAfterASaveDoesNotSaveTwice() async {
        let host = Host()
        host.route = reported(.local, save: true)
        host.createResults = [.saved(id: "sec_1", name: "KEY")]
        host.answerError = GoatCoreError.transportBackpressure
        let flow = host.flow()
        let first = await flow.send(submission, saveAs: "KEY", seen: host.route)
        XCTAssertFalse(first)
        XCTAssertEqual(flow.notice, .sendFailed)
        host.answerError = nil
        let second = await flow.send(submission, saveAs: "KEY", seen: host.route)
        XCTAssertTrue(second)
        XCTAssertEqual(host.created, ["KEY"])
        XCTAssertEqual(host.answers.count, 1)
    }

    func testAnUncertainSaveIsNeverCreatedAgain() async {
        let host = Host()
        host.route = reported(.local, save: true)
        host.createResults = [.uncertain]
        let flow = host.flow()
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

    func testARefusedSaveOffersSendOnce() async {
        let host = Host()
        host.route = reported(.local, save: true)
        host.createResults = [.nameTaken, .refused]
        let flow = host.flow()
        _ = await flow.send(submission, saveAs: "KEY", seen: host.route)
        XCTAssertEqual(host.created, ["KEY", "KEY_2"])
        XCTAssertEqual(flow.notice, .saveRefused)
        let sent = await flow.send(submission, saveAs: nil, seen: host.route)
        XCTAssertTrue(sent)
    }

    func testSaveIsIgnoredWhenTheHostDoesNotAllowIt() async {
        let host = Host()
        host.route = reported(.local)
        let sent = await host.flow().send(submission, saveAs: "KEY", seen: host.route)
        XCTAssertTrue(sent)
        XCTAssertTrue(host.created.isEmpty)
    }

    func testRouteStoreTellsAnOlderHostFromAFailedCheck() async {
        let store = SecretRouteStore()
        let older = await store.check("k", details: nil) { nil }
        XCTAssertEqual(older, .notReported)
        let failed = await store.check("k", details: nil) { throw GoatCoreError.transportBackpressure }
        XCTAssertEqual(failed, .failed)
        XCTAssertEqual(store.state("k"), .failed)
        let hub = await store.check("h", details: nil) { .hubUnconfirmed(hub: "hub-1") }
        XCTAssertTrue(hub.locksInput)
        store.trustHub("h")
        let trusted = await store.check("h", details: nil) { .hubUnconfirmed(hub: "hub-1") }
        XCTAssertFalse(trusted.locksInput)
        XCTAssertEqual(store.state("h"), trusted)
        let own = await store.check("k", details: SecretVaultDetails(route: SecretRouteTrust(tier: .unverified))) { .notReported }
        XCTAssertTrue(own.locksInput)
    }
}
