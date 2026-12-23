import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 27: answering a request of another computer from the Inbox (AUDIT_CROSS_DEVICE_ANSWERS I1 to I6).
@MainActor
final class Build27InboxAnswersTests: XCTestCase {
    private typealias Host = Build27InboxHost

    private func open(_ item: InboxDecisionItem, _ host: Build27InboxHost, _ model: InboxViewModel) async -> InboxDecisionItem {
        await model.loadRequest(item, client: host.client)
        return model.presented(item, client: host.client)
    }

    private func shown(_ item: InboxDecisionItem, _ host: Build27InboxHost, _ model: InboxViewModel) -> String? {
        model.access(for: item, client: host.client).requestID
    }

    private func assertSent(
        _ host: Build27InboxHost, _ requestID: String, _ outcome: String, file: StaticString = #filePath, line: UInt = #line
    ) throws -> [String: Any] {
        let sent = try XCTUnwrap(host.answers().last?.params, "nothing was sent", file: file, line: line)
        XCTAssertEqual(sent["threadId"] as? String, Host.thread, file: file, line: line)
        XCTAssertEqual(sent["requestId"] as? String, requestID, file: file, line: line)
        XCTAssertEqual(sent["outcome"] as? String, outcome, file: file, line: line)
        XCTAssertEqual((sent["machine"] as? [String: Any])?["nodeId"] as? String, Host.workerNode, file: file, line: line)
        return sent
    }

    // MARK: I2, I3: the real request

    func testARelayedResendIsAnsweredWithItsRealRequest() async throws {
        for (choice, outcome) in [("resend", "resend"), ("dropped", "dropped")] {
            let host = try await Host(), model = InboxViewModel()
            let summary = "The engine did not start. This message may not have arrived."
            host.server.lines = [Host.opened(1, "resend:r1", "resend", summary)]
            let listed = try await host.list(Host.summary("resend", summary))
            let card = await open(listed, host, model)

            XCTAssertTrue(card.canOperate)
            let question = try XCTUnwrap(card.questions.first)
            XCTAssertEqual(question.question, summary)
            model.questionSelections[InboxViewModel.draftKey(itemID: card.id, questionID: question.id)] = [choice]
            let sent = await model.submitAnswers(item: card, routes: host.routes, shown: shown(card, host, model))
            XCTAssertTrue(sent)
            _ = try assertSent(host, "resend:r1", outcome)
        }
    }

    func testARelayedQuestionIsAnsweredWithItsOwnQuestionId() async throws {
        let host = try await Host(), model = InboxViewModel()
        host.server.lines = [Host.opened(1, "q1", "question", "Which branch?", ["item": ["type": "user_input_request", "questions": [
            ["id": "branch", "header": "Branch", "question": "Which branch?", "options": [["label": "main"], ["label": "dev"]]],
        ]]])]
        let listed = try await host.list(Host.summary("question", "Which branch?"))
        XCTAssertEqual(listed.questions, [])
        let card = await open(listed, host, model)

        XCTAssertEqual(card.questions.map(\.id), ["branch"])
        model.questionSelections[InboxViewModel.draftKey(itemID: card.id, questionID: "branch")] = ["dev"]
        let sent = await model.submitAnswers(item: card, routes: host.routes, shown: shown(card, host, model))
        XCTAssertTrue(sent)
        XCTAssertEqual(try assertSent(host, "q1", "answered")["answers"] as? [String: String], ["branch": "dev"])
    }

    func testARelayedApprovalShowsItsCommandAndSendsTheAnswer() async throws {
        let host = try await Host(), model = InboxViewModel()
        host.server.lines = [Host.opened(1, "a1", "approval", "Run a command", ["approval": [
            "kind": "command", "prompt": "rm -rf build", "options": [["decision": "accept", "label": "Allow"], ["decision": "decline", "label": "Refuse"]],
        ]])]
        let listed = try await host.list(Host.summary("approval", "Run a command"))
        XCTAssertFalse(model.presented(listed, client: host.client).canOperate, "a summary alone never enables an approval")
        let card = await open(listed, host, model)

        XCTAssertEqual(card.approval?.detail, "rm -rf build")
        XCTAssertEqual(card.approval?.options.map(\.label), ["Allow", "Refuse"])
        let sent = await model.respondApprovalNow(item: card, action: .approve, client: host.client, shown: shown(card, host, model))
        XCTAssertTrue(sent)
        _ = try assertSent(host, "a1", "accept")
    }

    func testARelayedDecisionSendsTheOptionOfItsThread() async throws {
        let host = try await Host(), model = InboxViewModel()
        host.server.lines = [Host.opened(1, "d1", "decision", "Ship it?", [
            "context": "All checks are green.", "recommended": "ship",
            "options": [["id": "ship", "label": "Ship", "consequence": "Goes out today"], ["id": "hold", "label": "Hold"]],
        ])]
        let card = await open(try await host.list(Host.summary("decision", "Ship it?")), host, model)

        XCTAssertEqual(card.decision?.options.map(\.id), ["ship", "hold"])
        XCTAssertEqual(card.decision?.recommendedOptionID, "ship")
        model.decisionOptionIDs[card.id] = "hold"
        let sent = await model.submitDecision(item: card, using: host.client, shown: shown(card, host, model))
        XCTAssertTrue(sent)
        XCTAssertEqual(try assertSent(host, "d1", "decided")["optionId"] as? String, "hold")
    }

    func testARelayedHandoffAndSecretReachTheirRequest() async throws {
        let host = try await Host(), model = InboxViewModel()
        host.server.lines = [Host.opened(1, "h1", "handoff", "Sign in", ["handoff": ["title": "Sign in to the bank", "target": ["kind": "browser"]]])]
        let handoff = await open(try await host.list(Host.summary("handoff", "Sign in")), host, model)
        XCTAssertEqual(handoff.handoff?.title, "Sign in to the bank")
        let completed = await model.respondHandoff(item: handoff, response: .complete, routes: host.routes, shown: shown(handoff, host, model))
        XCTAssertTrue(completed)
        _ = try assertSent(host, "h1", "accept")

        host.server.lines = [Host.opened(1, "s1", "secret", "API key", ["secret": ["kind": "value", "label": "API key", "reason": "To deploy"]])]
        let secret = await open(try await host.list(Host.summary("secret", "API key")), host, model)
        XCTAssertEqual(secret.secret?.label, "API key")
        model.secretValues[secret.id] = "test-value"
        let saved = await model.submitSecret(item: secret, routes: host.routes, declined: false, shown: shown(secret, host, model))
        XCTAssertTrue(saved)
        XCTAssertEqual(host.answers("answer_secret_request").last?.params["requestId"] as? String, "s1")
    }

    func testADirectItemWithALongTitleCanBeAnsweredAfterLoading() async throws {
        let host = try await Host(), model = InboxViewModel()
        host.server.lines = [Host.opened(1, "a7", "approval", "Run a command", ["approval": ["kind": "command", "prompt": "make"]])]
        let listed = try await host.list([
            "id": "pending:\(Host.thread):a7", "source": "pending_request", "kind": "approval", "status": "open", "truncated": true,
            "title": "Run a command", "from": ["threadId": Host.thread, "threadTitle": String(repeating: "t", count: 201)],
            "pending": ["threadId": Host.thread, "requestId": "a7", "kind": "approval", "approval": ["kind": "command", "prompt": "make"]],
            "createdAt": "2026-12-23T08:00:00Z",
        ])
        let card = await open(listed, host, model)
        let sent = await model.respondApprovalNow(item: card, action: .deny, client: host.client, shown: shown(card, host, model))
        XCTAssertTrue(sent)
        XCTAssertEqual(host.answers().last?.params["requestId"] as? String, "a7")
        XCTAssertNil(host.answers().last?.params["machine"])
    }

    func testARequestBehindTheNewestPageIsFound() async throws {
        let host = try await Host(), model = InboxViewModel()
        host.server.older = [Host.opened(1, "a1", "approval", "Run a command", ["approval": ["kind": "command", "prompt": "make"]])]
        host.server.lines = [["seq": 900, "at": "2026-12-23T08:10:00Z", "type": "run.started", "runId": "r", "inputIds": [String]()]]
        let card = await open(try await host.list(Host.summary("approval", "Run a command")), host, model)
        XCTAssertTrue(card.canOperate)
    }

    // MARK: I3: which request

    func testTheSameSummaryWinsAndThenTheNewestOfTheKind() async throws {
        let host = try await Host()
        func approval(_ seq: Int, _ id: String, _ summary: String) -> [String: Any] {
            Host.opened(seq, id, "approval", summary, ["approval": ["kind": "command", "prompt": "run \(id)"]])
        }
        host.server.lines = [approval(1, "a1", "Run tests"), approval(2, "a2", "Push"), approval(3, "a3", "Deploy"), Host.opened(4, "q1", "question", "Which?")]
        let named = await open(try await host.list(Host.summary("approval", "Push")), host, InboxViewModel())
        XCTAssertEqual(named.approval?.detail, "run a2")
        let unnamed = await open(try await host.list(Host.summary("approval", "Something else")), host, InboxViewModel())
        XCTAssertEqual(unnamed.approval?.detail, "run a3")
    }

    func testAnExactIdIsNeverReplacedByAnotherRequest() async throws {
        let host = try await Host(), model = InboxViewModel()
        host.server.lines = [Host.opened(1, "a2", "approval", "Run a command", ["approval": ["kind": "command", "prompt": "make"]])]
        var wire = Host.summary("approval", "Run a command")
        wire["id"] = "pending:\(Host.thread):a1"
        wire["dock"] = ["threadId": Host.thread, "requestId": "a1", "kind": "approval"]
        let listed = try await host.list(wire)
        let card = await open(listed, host, model)
        XCTAssertFalse(card.canOperate)
        XCTAssertEqual(model.access(for: listed, client: host.client).state, .failed(.closed))
    }

    func testTheRequestOnScreenStaysWhileItIsOpenAndAChoiceNeverMovesToTheNextOne() async throws {
        let host = try await Host(), model = InboxViewModel()
        func decision(_ seq: Int, _ id: String, _ summary: String) -> [String: Any] {
            Host.opened(seq, id, "decision", summary, ["options": [["id": "yes", "label": "Yes \(id)"], ["id": "no", "label": "No"]]])
        }
        host.server.lines = [decision(1, "d1", "First")]
        let first = await open(try await host.list(Host.summary("decision", "First")), host, model)
        XCTAssertEqual(first.decision?.options.first?.label, "Yes d1")
        model.decisionOptionIDs[first.id] = "yes"

        host.server.lines += [decision(2, "d2", "Second")]
        let listed = try await host.list(Host.summary("decision", "Second", at: "2026-12-23T08:05:00Z"))
        XCTAssertEqual(listed.id, first.id, "the hub gives the next request the same id")
        let kept = await open(listed, host, model)
        XCTAssertEqual(kept.decision?.options.first?.label, "Yes d1")
        XCTAssertEqual(model.decisionOptionIDs[first.id], "yes")

        host.server.lines += [Host.resolved(3, "d1")]
        let next = await open(listed, host, model)
        XCTAssertEqual(next.decision?.options.first?.label, "Yes d2")
        XCTAssertNil(model.decisionOptionIDs[first.id])
    }

    func testAStagedApprovalAnswersTheRequestThatWasOnScreen() async throws {
        let host = try await Host(), scheduler = ManualInboxUndoScheduler()
        let model = InboxViewModel(scheduler: scheduler)
        func approval(_ seq: Int, _ id: String) -> [String: Any] {
            Host.opened(seq, id, "approval", "Run a command", ["approval": ["kind": "command", "prompt": id]])
        }
        host.server.lines = [approval(1, "a1")]
        let listed = try await host.list(Host.summary("approval", "Run a command"))
        let card = await open(listed, host, model)
        model.stageApproval(item: card, action: .approve, queue: [card], client: host.client, shown: shown(card, host, model))
        host.server.lines = [approval(1, "a1"), Host.resolved(2, "a1"), approval(3, "a2")]
        await model.loadRequest(listed, client: host.client)
        await model.flushStaged()
        XCTAssertEqual(host.answers().compactMap { $0.params["requestId"] as? String }, ["a1"])
    }

    /// A tap can run after the next request of the thread was read. That one was never on screen.
    func testAnAnswerForARequestThatLeftTheScreenIsNotSent() async throws {
        let host = try await Host(), model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        func approval(_ seq: Int, _ id: String) -> [String: Any] {
            Host.opened(seq, id, "approval", "Run a command", ["approval": ["kind": "command", "prompt": id]])
        }
        host.server.lines = [approval(1, "a1")]
        let listed = try await host.list(Host.summary("approval", "Run a command"))
        let card = await open(listed, host, model), onScreen = shown(listed, host, model)
        XCTAssertEqual(onScreen, "a1")
        host.server.lines = [approval(1, "a1"), Host.resolved(2, "a1"), approval(3, "a2")]
        await model.loadRequest(listed, client: host.client)
        for request in [onScreen, nil] {
            let sent = await model.respondApprovalNow(item: card, action: .approve, client: host.client, shown: request)
            XCTAssertFalse(sent)
            model.stageApproval(item: card, action: .approve, queue: [card], client: host.client, shown: request)
            await model.flushStaged()
        }
        XCTAssertEqual(host.answers().count, 0)
        XCTAssertNotNil(model.itemErrors[listed.id])
        model.stageApproval(item: card, action: .approve, queue: [card], client: host.client, shown: shown(listed, host, model))
        XCTAssertNil(model.itemErrors[listed.id], "the tap was accepted")
        model.undoStaged(itemID: listed.id)
        let sent = await model.respondApprovalNow(item: card, action: .approve, client: host.client, shown: shown(listed, host, model))
        XCTAssertTrue(sent)
        _ = try assertSent(host, "a2", "accept")
    }

    func testTheNextRequestOfAnAnsweredItemCanBeTriedAgain() async throws {
        let host = try await Host(), model = InboxViewModel()
        host.server.lines = [Host.opened(1, "resend:r1", "resend", "Lost")]
        let card = await open(try await host.list(Host.summary("resend", "Lost")), host, model)
        model.questionSelections[InboxViewModel.draftKey(itemID: card.id, questionID: "goat2:resend")] = ["resend"]
        let sent = await model.submitAnswers(item: card, routes: host.routes, shown: shown(card, host, model))
        XCTAssertTrue(sent)
        let next = try await host.list(Host.summary("resend", "Lost too", at: "2026-12-23T09:00:00Z"))
        XCTAssertEqual(next.id, card.id)
        host.server.readFails = true
        _ = await open(next, host, model)
        XCTAssertEqual(model.access(for: next, client: host.client).state, .failed(.unreachable))
    }

    /// The outbox took the approval while the hub was away, and the computer refused it later.
    func testAnApprovalRefusedAfterTheOutboxCanBeAnsweredAgain() async throws {
        let host = try await Host(), model = InboxViewModel()
        host.server.lines = [Host.opened(1, "a1", "approval", "Run a command", ["approval": ["kind": "command", "prompt": "make"]])]
        let listed = try await host.list(Host.summary("approval", "Run a command"))
        let card = await open(listed, host, model)
        let sent = await model.respondApprovalNow(item: card, action: .approve, client: host.client, shown: shown(listed, host, model))
        XCTAssertTrue(sent)
        _ = await open(listed, host, model)
        XCTAssertEqual(model.access(for: listed, client: host.client).state, .answered)

        let defaults = try XCTUnwrap(UserDefaults(suiteName: "b27-refused")), store = RefusedOfflineApprovalStore(defaults: defaults)
        defer { defaults.removePersistentDomain(forName: "b27-refused") }
        func refuse(_ requestID: String) {
            store.record(RefusedOfflineApproval(
                id: InboxOutboxEntryID.approval(requestID, key: UUID().uuidString), environmentID: Host.hubEnv, machineID: Host.workerNode,
                threadID: Host.thread, reason: nil
            ))
        }
        refuse("a")
        _ = await open(listed, host, model)
        XCTAssertEqual(model.access(for: listed, client: host.client).state, .answered, "another request was refused")
        refuse("a1")
        let again = await open(listed, host, model)
        XCTAssertTrue(again.canOperate)
        XCTAssertEqual(shown(listed, host, model), "a1")
    }

    /// The Decisions screen releases its model from a plain main queue turn. An isolated deinit aborts there on iOS 26.0.
    func testAModelThatHeardRefusalsCanBeReleasedOutsideATask() throws {
        let released = expectation(description: "released")
        DispatchQueue.main.async {
            let model = InboxViewModel()
            model.refusals = InboxRefusalObserver { [weak model] in model?.noteRefusedAnswers($0) }
            DispatchQueue.main.async { released.fulfill() }
        }
        wait(for: [released], timeout: 10)
        let source = try String(contentsOf: URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("Sources/Features/Inbox/InboxViewModel+Requests.swift"), encoding: .utf8)
        XCTAssertFalse(source.contains("isolated deinit {"), "macOS does not abort, so the source is read too")
    }

    // MARK: I1, I5: permission and state

    func testASummaryIsNotAMissingPermission() async throws {
        let operating = try await Host()
        operating.server.lines = [Host.opened(1, "resend:r1", "resend", "Lost")]
        let listed = try await operating.list(Host.summary("resend", "Lost")), model = InboxViewModel()
        XCTAssertEqual(
            model.access(for: listed, client: operating.client),
            InboxRequestAccess(canOperate: true, isPermissionMissing: false, state: .needsLoading, machineName: "macmini")
        )
        await model.loadRequest(listed, client: operating.client)
        XCTAssertEqual(model.access(for: listed, client: operating.client).state, .ready)

        let reading = try await Host(scopes: ["orchestration:read"]), other = InboxViewModel()
        reading.server.lines = operating.server.lines
        let seen = try await reading.list(Host.summary("resend", "Lost"))
        let card = await open(seen, reading, other)
        XCTAssertTrue(other.access(for: seen, client: reading.client).isPermissionMissing)
        XCTAssertFalse(card.canOperate, "the request is loaded, and this phone still may not answer it")
        XCTAssertFalse(card.questions.isEmpty)
    }

    func testAFailedReadCanBeTriedAgain() async throws {
        let host = try await Host(), model = InboxViewModel()
        host.server.readFails = true
        let listed = try await host.list(Host.summary("resend", "Lost"))
        _ = await open(listed, host, model)
        XCTAssertEqual(model.access(for: listed, client: host.client).state, .failed(.unreachable))
        host.server.readFails = false
        host.server.lines = [Host.opened(1, "resend:r1", "resend", "Lost")]
        let card = await open(listed, host, model)
        XCTAssertTrue(card.canOperate)
    }

    func testAFullAccessEscalationIsAnsweredOnItsOwnComputer() async throws {
        let host = try await Host(), model = InboxViewModel()
        host.server.lines = [Host.opened(1, "escalation_1", "approval", "Full access", ["approval": ["kind": "permission", "prompt": "Full access"]])]
        let listed = try await host.list(Host.summary("approval", "Full access"))
        let card = await open(listed, host, model)
        XCTAssertEqual(model.access(for: listed, client: host.client).state, .ownerOnly)
        XCTAssertFalse(card.canOperate)

        let direct = try await host.list([
            "id": "pending:\(Host.thread):escalation_2", "source": "pending_request", "kind": "approval", "status": "open", "title": "Full access",
            "from": ["threadId": Host.thread], "createdAt": "2026-12-23T08:00:00Z",
            "pending": ["threadId": Host.thread, "requestId": "escalation_2", "kind": "approval", "approval": ["kind": "permission", "prompt": "Full access"]],
        ])
        XCTAssertEqual(InboxViewModel().access(for: direct, client: host.client).state, .ownerOnly)
        do {
            try await host.client.resolveDecision(decisionID: direct.id, action: .approve)
            XCTFail("the computer refuses this answer from a phone")
        } catch {}
        XCTAssertEqual(host.answers().count, 0)
    }

    func testAnItemWithoutAMatchStaysRefused() async throws {
        let host = try await Host(), model = InboxViewModel()
        let listed = try await host.list(Host.summary("approval", "Run a command"))
        let card = await open(listed, host, model)
        XCTAssertFalse(card.canOperate)
        XCTAssertEqual(model.access(for: listed, client: host.client).state, .failed(.closed))
        do {
            try await host.client.resolveDecision(decisionID: listed.id, action: .approve)
            XCTFail("a summary has no request to answer")
        } catch {}
        XCTAssertEqual(host.answers().count, 0)
    }

    func testAnAnsweredRequestIsNotOfferedAgain() async throws {
        let host = try await Host(), model = InboxViewModel()
        host.server.lines = [Host.opened(1, "resend:r1", "resend", "Lost")]
        let listed = try await host.list(Host.summary("resend", "Lost"))
        let card = await open(listed, host, model)
        model.questionSelections[InboxViewModel.draftKey(itemID: card.id, questionID: "goat2:resend")] = ["resend"]
        let sent = await model.submitAnswers(item: card, routes: host.routes, shown: shown(card, host, model))
        XCTAssertTrue(sent)
        let after = await open(listed, host, model)
        XCTAssertEqual(model.access(for: listed, client: host.client).state, .answered)
        XCTAssertFalse(after.canOperate)
    }

    // MARK: I6: one key for one answer

    func testALostAnswerIsSentAgainUnderTheSameKey() async throws {
        let host = try await Host(), model = InboxViewModel()
        host.server.lines = [Host.opened(1, "resend:r1", "resend", "Lost")]
        let card = await open(try await host.list(Host.summary("resend", "Lost")), host, model)
        func answer(_ choice: String) async throws {
            try await host.client.answerDecision(decisionID: card.id, answers: ["goat2:resend": .text(choice)])
        }
        host.server.answerWith(ok: false, code: "unknown_outcome", message: "The answer may have arrived.")
        try? await answer("resend")
        try? await answer("resend")
        try? await answer("dropped")
        var keys = host.answers().compactMap(\.key)
        XCTAssertEqual(keys.count, 3)
        guard keys.count == 3 else { return }
        XCTAssertEqual(keys[0], keys[1], "the same answer again")
        XCTAssertNotEqual(keys[1], keys[2], "another answer is another command")

        // The host repeats a stored refusal for a key it knows, so a refused answer needs a new one.
        host.server.answerWith(ok: false, code: "not_allowed", message: "Not now.")
        try? await answer("resend")
        host.server.answerWith(ok: true)
        try await answer("resend")
        keys = host.answers().compactMap(\.key)
        XCTAssertEqual(keys.count, 5)
        guard keys.count == 5 else { return }
        XCTAssertNotEqual(keys[3], keys[4])
    }

    func testAnApprovalTriedAgainKeepsItsKey() async throws {
        let host = try await Host(), model = InboxViewModel()
        host.server.lines = [Host.opened(1, "a1", "approval", "Run a command", ["approval": ["kind": "command", "prompt": "make"]])]
        let card = await open(try await host.list(Host.summary("approval", "Run a command")), host, model)
        host.server.answerWith(ok: false, message: "The connection closed.")
        for _ in 0..<2 { _ = await model.respondApprovalNow(item: card, action: .approve, client: host.client, shown: shown(card, host, model)) }
        let keys = host.answers().compactMap(\.key)
        XCTAssertEqual(keys.count, 2)
        XCTAssertEqual(Set(keys).count, 1)
    }

    // MARK: Texts and chips

    func testInboxTextsExistInNineLanguages() throws {
        let strings = try Self.catalog()
        for key in [
            "Submit answers", "Resend", "Drop", "Delivery uncertain", "Loading the request from %1$@…", "Answer this in GOAT on %1$@.",
            "Could not load the request from %1$@.", "The request changed before your answer was sent. Check it and answer again.", "This request can no longer be answered here. Open the thread to see what happened.",
            "This connection cannot respond to approvals.", "This connection cannot submit answers.",
            "This connection cannot answer decisions.", "This connection cannot respond to secret requests.",
            "This connection cannot respond to handoffs.",
        ] {
            try Self.assertNineLanguages(strings, "source:" + key)
        }
    }

    func testTheBotsRowOfThreadsIsTranslated() throws {
        try Self.assertNineLanguages(Self.catalog(), "threads_bots_fold_running")
        for locale in ["de", "es", "fr", "ja", "pt-BR", "ru", "zh"] {
            let text = MobileFeatureL10n.format(.threadsBotsFoldRunning, locale: Locale(identifier: locale), 3)
            XCTAssertTrue(text.contains("3"), text)
            XCTAssertFalse(text.contains("%"), text)
        }
    }

    private static func catalog() throws -> [String: Any] {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Resources/Localizable.xcstrings")
        let root = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
        return try XCTUnwrap(root["strings"] as? [String: Any])
    }

    private static func assertNineLanguages(_ strings: [String: Any], _ key: String) throws {
        let entry = strings[key] as? [String: Any], localizations = entry?["localizations"] as? [String: Any] ?? [:]
        XCTAssertEqual(Set(localizations.keys), ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"], key)
        let words = localizations.compactMapValues { (($0 as? [String: Any])?["stringUnit"] as? [String: Any])?["value"] as? String }
        XCTAssertFalse(words.values.contains(""), key)
        let placeholder = key.contains("%1$@") ? "%1$@" : key == "threads_bots_fold_running" ? "%lld" : ""
        if !placeholder.isEmpty { XCTAssertTrue(words.values.allSatisfy { $0.contains(placeholder) }, key) }
    }

    /// The machine chip beside them is a low capsule in a 44 pt target too.
    func testAKindChipIsA34PointCapsuleInA44PointTarget() throws {
        let renderer = ImageRenderer(content: InboxKindFilterChip(title: "Approvals", count: 2, isSelected: true) {}.environment(\.goatPalette, .light))
        renderer.scale = 1
        let image = try XCTUnwrap(renderer.cgImage)
        XCTAssertEqual(image.height, 44)
        var pixels = [UInt8](repeating: 0, count: image.width * image.height * 4)
        let context = try XCTUnwrap(CGContext(
            data: &pixels, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width * 4,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        // A column left of the words crosses only the capsule.
        let column = 13, opaque = (0..<image.height).filter { pixels[($0 * image.width + column) * 4 + 3] > 200 }.count
        XCTAssertEqual(opaque, 34, accuracy: 2)
    }
}
