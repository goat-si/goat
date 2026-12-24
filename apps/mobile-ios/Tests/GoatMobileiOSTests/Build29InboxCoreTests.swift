import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The core's own vectors (crates/goat2-client-core/tests/fixtures/inbox-requests.json). They run through the stand-in of swift
/// test, and through the real core when the package links it.
final class Build29InboxCoreTests: XCTestCase {
    private typealias Wire = [String: Any]

    private func cases(_ section: String) throws -> [Wire] {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../../../..").standardized
        let path = ProcessInfo.processInfo.environment["GOAT_INBOX_VECTORS"].map { URL(fileURLWithPath: $0) }
            ?? root.appendingPathComponent("crates/goat2-client-core/tests/fixtures/inbox-requests.json")
        let golden = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: path)) as? Wire)
        let found = try XCTUnwrap((golden["sections"] as? Wire)?[section] as? [Wire])
        XCTAssertFalse(found.isEmpty)
        return found
    }

    private func name(_ value: Any) -> String {
        let text = String(describing: value)
        return text.prefix(1).lowercased() + text.dropFirst()
    }

    private func pick<T>(_ all: [T], _ name: Any?) throws -> T { try XCTUnwrap(all.first { self.name($0) == name as? String }, "\(name ?? "nil")") }

    private let kinds: [FfiInboxRequestKind] = [.approval, .question, .decision, .resend, .signin, .secret, .handoff, .unsupported]
    private let readinesses: [FfiInboxReadiness] = [.ready, .needsLoading, .ownerOnly, .unsupported]
    private let phases: [FfiInboxRequestPhase] = [
        .needsLoading, .loading, .ready, .submitting, .resolved, .stale, .unreachable, .ownerOnly, .unsupported,
    ]
    private let actions: [FfiInboxAction] = [
        .accept, .acceptForSession, .acceptAlways, .decline, .cancel, .answer, .decide, .resend, .drop, .takeOver, .save, .saveLogin, .saveCard,
        .reference,
    ]
    private let failures: [FfiInboxAnswerFailure] = [.closed, .refused, .unknown]

    private func facts(_ wire: Wire) throws -> FfiInboxRequestFacts {
        FfiInboxRequestFacts(
            kind: try pick(kinds, wire["kind"]), approvalDecisions: wire["approvalDecisions"] as? [String] ?? [],
            hasOptions: wire["hasOptions"] as? Bool ?? false, secretKind: wire["secretKind"] as? String
        )
    }

    private func wire(_ facts: FfiInboxRequestFacts) -> Wire {
        ["kind": name(facts.kind), "approvalDecisions": facts.approvalDecisions, "hasOptions": facts.hasOptions, "secretKind": facts.secretKind ?? NSNull()]
    }

    private func wire(_ machine: FfiInboxMachineRef?) -> Any { machine.map { ["nodeId": $0.nodeId, "name": $0.name] } ?? NSNull() }

    private func assertSame(_ got: Any, _ expected: Any?, _ label: Any?, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(got as? NSObject, expected as? NSObject, "\(label ?? "")", file: file, line: line)
    }

    func testTheJoinedListAndTheWayOfEachAnswer() throws {
        for test in try cases("fleet") {
            let input = try XCTUnwrap(test["input"] as? Wire), fleet = InboxFleetHandle()
            for step in input["steps"] as? [Wire] ?? [] {
                let environment = step["environmentId"] as? String ?? ""
                switch step["op"] as? String {
                case "computers":
                    _ = fleet.setComputers(computers: (step["computers"] as? [Wire] ?? []).map {
                        FfiInboxComputer(
                            environmentId: $0["environmentId"] as? String ?? "", nodeId: $0["nodeId"] as? String, name: $0["name"] as? String,
                            isConnected: $0["isConnected"] as? Bool ?? false
                        )
                    })
                case "list":
                    let items = try JSONSerialization.data(withJSONObject: step["items"] ?? [])
                    _ = try fleet.applyList(environmentId: environment, itemsJson: String(decoding: items, as: UTF8.self))
                default: _ = fleet.removeComputer(environmentId: environment)
                }
            }
            let rows: [Wire] = fleet.rows().map { row in
                [
                    "key": row.key, "environmentId": row.environmentId, "itemId": row.itemId, "ownerId": row.ownerId,
                    "ownerName": row.ownerName ?? NSNull(), "threadId": row.threadId, "requestId": row.requestId ?? NSNull(), "title": row.title,
                    "createdAt": row.createdAt, "readiness": name(row.readiness), "revision": row.revision, "facts": wire(row.facts),
                    "routedToParent": row.routedToParent, "routeEnvironmentId": row.routeEnvironmentId, "routeMachine": wire(row.routeMachine),
                    "isConnected": row.isConnected,
                ]
            }
            let targets: [Any] = try (input["refs"] as? [Wire] ?? []).map { asked in
                let ref = try XCTUnwrap(asked["ref"] as? Wire)
                do {
                    let target = try fleet.answerTarget(wanted: FfiInboxRequestRef(
                        environmentId: ref["environmentId"] as? String, threadId: ref["threadId"] as? String, itemId: ref["itemId"] as? String,
                        requestId: ref["requestId"] as? String
                    ), loadedRequestId: asked["loaded"] as? String)
                    return [
                        "environmentId": target.environmentId, "machine": wire(target.machine), "threadId": target.threadId,
                        "requestId": target.requestId, "key": target.key, "isConnected": target.isConnected,
                    ] as Wire
                } catch let refusal as FfiInboxAnswerRefusal {
                    return name(refusal)
                }
            }
            assertSame(rows, (test["expect"] as? Wire)?["rows"], test["name"])
            assertSame(targets, (test["expect"] as? Wire)?["targets"], test["name"])
        }
    }

    func testTheRequestBehindASummary() throws {
        for test in try cases("matchRequest") {
            let input = try XCTUnwrap(test["input"] as? Wire), listed = try XCTUnwrap(input["listed"] as? Wire)
            let open = try (input["open"] as? [Wire] ?? []).map { request in
                let kind = try pick(kinds, request["kind"])
                return FfiInboxOpenRequest(
                    requestId: request["requestId"] as? String ?? "", kind: kind, texts: request["texts"] as? [String] ?? [],
                    facts: FfiInboxRequestFacts(kind: kind, approvalDecisions: [], hasOptions: false, secretKind: nil), readiness: .ready,
                    openedJson: "{}", itemJson: nil
                )
            }
            let match = inboxMatchRequest(
                listed: FfiInboxListedRequest(
                    requestId: listed["requestId"] as? String, kind: try pick(kinds, listed["kind"]), words: listed["words"] as? [String] ?? []
                ), open: open, keeping: input["keeping"] as? String, answered: input["answered"] as? [String] ?? []
            )
            XCTAssertEqual(match, test["expect"] as? String, "\(test["name"] ?? "")")
        }
        for test in try cases("ownerOnlyRequest") {
            XCTAssertEqual(inboxIsOwnerOnlyRequest(requestId: (test["input"] as? Wire)?["requestId"] as? String ?? ""), test["expect"] as? Bool)
        }
    }

    func testTheAnswersOfARequestAndTheirCommands() throws {
        for test in try cases("availableActions") {
            let input = try XCTUnwrap(test["input"] as? Wire)
            let offered = inboxAvailableActions(
                facts: try facts(try XCTUnwrap(input["facts"] as? Wire)), phase: try pick(phases, input["phase"]),
                canOperate: input["canOperate"] as? Bool ?? false
            )
            assertSame(offered.map(name), test["expect"], test["name"])
        }
        for test in try cases("actionCommand") {
            let input = try XCTUnwrap(test["input"] as? Wire), kind = try pick(kinds, input["kind"])
            for action in input["actions"] as? [String] ?? [] {
                let command: Any = inboxActionCommand(kind: kind, action: try pick(actions, action)).map {
                    ["command": $0.command, "outcome": $0.outcome ?? NSNull(), "answerType": $0.answerType ?? NSNull(), "keepsOpen": $0.keepsOpen] as Wire
                } ?? NSNull()
                assertSame(command, (test["expect"] as? Wire)?[action], "\(kind) \(action)")
            }
        }
        for test in try cases("answerFailure") {
            XCTAssertEqual(name(inboxAnswerFailure(reason: (test["input"] as? Wire)?["reason"] as? String)), test["expect"] as? String)
        }
    }

    func testOneRequestFromItsSummaryToItsAnswer() throws {
        for test in try cases("transitions") {
            var state = inboxRequestStateNew()
            let steps: [Wire] = try ((test["input"] as? Wire)?["events"] as? [Wire] ?? []).map { event in
                let next = inboxRequestTransition(state: state, event: try read(event))
                state = next.state
                return ["isApplied": next.isApplied, "state": [
                    "phase": name(state.phase), "requestId": state.requestId ?? NSNull(), "listedRequestId": state.listedRequestId ?? NSNull(),
                    "isListed": state.isListed, "listedReadiness": name(state.listedReadiness), "listedRevision": state.listedRevision,
                    "revision": state.revision, "answeredRequestIds": state.answeredRequestIds, "isUnconfirmed": state.isUnconfirmed,
                ] as Wire]
            }
            assertSame(steps, test["expect"], test["name"])
        }
    }

    private func read(_ event: Wire) throws -> FfiInboxRequestEvent {
        let request = event["requestId"] as? String
        switch event["type"] as? String {
        case "listed":
            return .listed(requestId: request, readiness: try pick(readinesses, event["readiness"]), revision: event["revision"] as? String ?? "")
        case "unlisted": return .unlisted
        case "load": return .load
        case "loaded": return .loaded(requestId: request ?? "", readiness: try pick(readinesses, event["readiness"]))
        case "loadedNothing": return .loadedNothing
        case "loadFailed": return .loadFailed
        case "submit": return .submit(requestId: request ?? "")
        case "accepted": return .accepted(keepsOpen: event["keepsOpen"] as? Bool ?? false)
        case "reopened": return .reopened(requestId: request ?? "")
        default: return .failed(failure: try pick(failures, event["failure"]))
        }
    }

    func testTheOpenRequestsOfAThread() throws {
        func open(_ lines: [Wire]) throws -> [FfiInboxOpenRequest] {
            try inboxOpenRequests(linesJson: String(decoding: JSONSerialization.data(withJSONObject: lines), as: UTF8.self))
        }
        let found = try open([
            ["seq": 5, "type": "request.resolved", "requestId": "old"],
            ["seq": 1, "type": "checkpoint", "fold": ["openRequests": [
                ["requestId": "old", "kind": "approval", "summary": "Old"], ["requestId": "s1", "kind": "secret", "secret": ["kind": "login", "label": "Mail"]],
            ]]],
            ["seq": 2, "type": "item.completed", "runId": "r1", "item": [
                "id": "i1", "prompt": "make", "options": [["decision": "acceptAlways", "label": "Always"], ["decision": "decline", "label": "No"]],
            ]],
            ["seq": 3, "type": "request.opened", "requestId": "a1", "kind": "approval", "runId": "r1", "itemId": "i1", "summary": "Run"],
            ["seq": 4, "type": "request.opened", "requestId": "a2", "kind": "approval", "runId": "r2", "itemId": "i1", "summary": "Run"],
            ["seq": 6, "type": "request.opened", "requestId": "escalation_1", "kind": "approval", "summary": "Full access"],
            ["seq": 7, "type": "request.opened", "requestId": "u1", "kind": "usage_limit"],
            ["seq": 8, "type": "request.opened", "requestId": "c1", "kind": "approval", "summary": "Call", "codeCellApproval": ["cellId": "c"]],
        ])
        XCTAssertEqual(found.map(\.requestId), ["s1", "a1", "a2", "escalation_1", "c1"])
        XCTAssertEqual(found.map(\.readiness), [.ready, .ready, .needsLoading, .ownerOnly, .ready])
        XCTAssertEqual(found.first?.facts.secretKind, "login")
        XCTAssertEqual(found.first?.texts, ["Mail"])
        XCTAssertEqual(found[1].facts.approvalDecisions, ["acceptAlways", "decline"])
        XCTAssertEqual(found[1].texts, ["Run", "make"])
        XCTAssertNotNil(found[1].itemJson)
        XCTAssertEqual(found[4].facts.approvalDecisions, ["accept", "decline", "cancel"])
        XCTAssertThrowsError(try inboxOpenRequests(linesJson: "{}")) { XCTAssertTrue($0 is FfiInboxListError) }
        XCTAssertThrowsError(try InboxFleetHandle().applyList(environmentId: "e", itemsJson: "nope"))
    }
}
