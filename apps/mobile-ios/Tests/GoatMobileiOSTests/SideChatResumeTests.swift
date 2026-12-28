import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// "Open side chat" goes back to the side chat a thread has. It starts one only when there is none.
@MainActor
final class SideChatResumeTests: XCTestCase {
    private typealias Host = LaunchedHost

    private func navigator(at ref: GoatThreadRef) -> GoatNavigator {
        let registry = GoatDestinationRegistry()
        registry.register(.thread) { _ in Text("thread") }
        let navigator = GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
        navigator.navigate(.thread(.existing(ref)))
        return navigator
    }

    private func ref(_ id: String, on machine: String = Host.env) -> GoatThreadRef {
        GoatThreadRef(environmentId: machine, threadId: HostScopedThreadID.format(environmentID: machine, threadID: id))
    }

    private func sideChat(_ id: String, of parent: String, created: String, answer: String = "", archived: Bool = false, node: String? = nil) -> [String: Any] {
        var card = Host.card(id, node: node)
        card["sideChatOf"] = parent
        card["createdAt"] = created
        card["latestAnswerExcerpt"] = answer
        if archived { card["archivedAt"] = "2026-12-28T10:00:00Z" }
        return card
    }

    private func connect(answering ids: [String]) async throws -> Host {
        let host = try await Host.connect(capabilities: Host.newHost)
        let answers = Answers(ids)
        host.fake.rpcResponder = { method, _ in
            guard method == "create_side_chat" else { return (true, "{}", nil) }
            return (true, #"{"threadId":"\#(answers.next())","title":"Side"}"#, nil)
        }
        return host
    }

    private func starts(_ host: Host) -> Int { host.fake.recordedRPCs.filter { $0.method == "create_side_chat" }.count }

    /// Taps Open side chat on the thread on top and returns the thread that opens.
    private func open(_ host: Host, _ navigator: GoatNavigator, from main: GoatThreadRef) async throws -> GoatThreadRef {
        let destinations = ThreadChromeDestinations.routed(through: navigator, thread: main, client: host.client)
        try XCTUnwrap(destinations.openSideChat)()
        for _ in 0..<500 {
            if case .thread(.existing(let top)) = navigator.path.last, top != main { return top }
            // discipline-allow: test-fixed-sleep bounded poll of the navigation
            try await Task.sleep(for: .milliseconds(4))
        }
        XCTFail("No side chat opened")
        throw CancellationError()
    }

    private func back(_ host: Host, _ navigator: GoatNavigator, from side: GoatThreadRef, to parent: String) throws {
        let destinations = ThreadChromeDestinations.routed(through: navigator, thread: side, client: host.client, sideChatParentThreadID: parent)
        try XCTUnwrap(destinations.backToMainThread)()
    }

    func testGoingToTheMainThreadAndBackKeepsTheSideChat() async throws {
        let host = try await connect(answering: ["s1", "s2"])
        let main = ref("main-a"), navigator = navigator(at: main)
        await host.emit(["type": "cards_changed", "cards": [Host.card("main-a")]])

        let first = try await open(host, navigator, from: main)
        try back(host, navigator, from: first, to: "main-a")
        XCTAssertEqual(navigator.path.last, .thread(.existing(main)))
        let beforeItsCard = try await open(host, navigator, from: main)
        XCTAssertEqual(beforeItsCard, first, "its card is still on the way")

        await host.emit(["type": "cards_changed", "cards": [sideChat("s1", of: "main-a", created: "2026-12-28T09:00:00Z", answer: "Yes")]])
        try back(host, navigator, from: first, to: "main-a")
        let again = try await open(host, navigator, from: main)
        XCTAssertEqual(again, first)
        XCTAssertEqual(starts(host), 1)
    }

    func testTheRuleFollowsTheCoreVectors() throws {
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../crates/goat2-client-core/tests/fixtures/side-chats.json")
        let root = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any])
        let cases = try XCTUnwrap(root["cases"] as? [[String: Any]])
        XCTAssertGreaterThanOrEqual(cases.count, 12)
        for test in cases {
            let cards = try XCTUnwrap(test["cards"] as? [[String: Any]]).map { card in
                FfiSideChatCard(
                    id: card["id"] as? String ?? "", machine: card["machine"] as? String ?? "", sideChatOf: card["sideChatOf"] as? String,
                    isArchived: card["archived"] as? Bool ?? false, hasConversation: card["conversation"] as? Bool ?? false,
                    createdMs: (card["createdMs"] as? NSNumber)?.int64Value
                )
            }
            let last = (test["last"] as? [String: Any]).map { FfiLastSideChat(id: $0["id"] as? String ?? "", hadCard: $0["hadCard"] as? Bool ?? false) }
            XCTAssertEqual(
                resumeSideChat(parentId: test["parent"] as? String ?? "", machine: test["machine"] as? String ?? "", cards: cards, last: last),
                test["resumes"] as? String, test["name"] as? String ?? ""
            )
        }
    }

    func testABareSideCommandResumesAndAQuestionStartsANewOne() async throws {
        let host = try await connect(answering: ["asked"])
        await host.emit(["type": "cards_changed", "cards": [
            Host.card("main-e"), sideChat("talk", of: "main-e", created: "2026-12-28T09:00:00Z", answer: "Yes"),
        ]])
        let resumed = try await host.client.openSideChat(threadID: Host.scoped("main-e"))
        XCTAssertEqual(resumed.id, Host.scoped("talk"))
        let asked = try await host.client.startSideChat(threadID: Host.scoped("main-e"), prompt: "Which file?")
        XCTAssertEqual(asked.id, Host.scoped("asked"))
        XCTAssertEqual(host.client.resumableSideChat(threadID: Host.scoped("main-e"))?.id, asked.id, "the one opened last")
    }

    func testAfterARestartTheConversationComesBackAndNotAnEmptySideChat() async throws {
        let host = try await connect(answering: ["new"])
        let main = ref("main-b"), navigator = navigator(at: main)
        await host.emit(["type": "cards_changed", "cards": [
            Host.card("main-b"), sideChat("talk", of: "main-b", created: "2026-12-28T09:00:00Z", answer: "Yes"),
            sideChat("empty", of: "main-b", created: "2026-12-28T09:30:00Z"), sideChat("other", of: "main-x", created: "2026-12-28T09:40:00Z", answer: "No"),
        ]])
        let opened = try await open(host, navigator, from: main)
        XCTAssertEqual(opened, ref("talk"))
        XCTAssertEqual(starts(host), 0)
    }

    func testAnArchivedSideChatIsNotReopened() async throws {
        let host = try await connect(answering: ["fresh"])
        let main = ref("main-c"), navigator = navigator(at: main)
        await host.emit(["type": "cards_changed", "cards": [
            Host.card("main-c"), sideChat("old", of: "main-c", created: "2026-12-28T09:00:00Z", answer: "Yes", archived: true),
        ]])
        let opened = try await open(host, navigator, from: main)
        XCTAssertEqual(HostScopedThreadID.rawThreadID(from: opened.threadId), "fresh")
        XCTAssertEqual(starts(host), 1)
    }

    func testASideChatOnAnotherMachineOpensAndComesBackThere() async throws {
        let host = try await connect(answering: ["r1", "r2"])
        let main = ref("main-d", on: "node-other"), navigator = navigator(at: main)
        await host.emit(["type": "cards_changed", "cards": [Host.card("main-d", node: "node-other")]])

        let first = try await open(host, navigator, from: main)
        let target = try host.client.resolveReadPageTarget(threadID: first.threadId, machineID: first.environmentId)
        XCTAssertEqual(target.remoteMachineNodeID, "node-other", "the machine of the main thread owns it")
        XCTAssertEqual(target.wireThreadID, "r1")

        await host.emit(["type": "cards_changed", "cards": [
            sideChat("r1", of: "main-d", created: "2026-12-28T09:00:00Z", answer: "Yes", node: "node-other"),
            sideChat("here", of: "main-d", created: "2026-12-28T09:30:00Z", answer: "Not this one"),
        ]])
        try back(host, navigator, from: first, to: "main-d")
        let again = try await open(host, navigator, from: main)
        let reopened = try host.client.resolveReadPageTarget(threadID: again.threadId, machineID: again.environmentId)
        XCTAssertEqual(reopened.wireThreadID, "r1")
        XCTAssertEqual(reopened.remoteMachineNodeID, "node-other")
        XCTAssertEqual(starts(host), 1)
    }
}

private final class Answers: @unchecked Sendable {
    private let lock = NSLock()
    private var ids: [String]
    init(_ ids: [String]) { self.ids = ids }
    func next() -> String { lock.withLock { ids.isEmpty ? "extra" : ids.removeFirst() } }
}
