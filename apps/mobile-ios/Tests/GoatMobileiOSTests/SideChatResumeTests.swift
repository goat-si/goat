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

    private func connect(answering ids: [String] = [], capabilities: [String] = Host.newHost) async throws -> Host {
        let host = try await Host.connect(capabilities: capabilities)
        await host.emit(Self.caughtUp)
        let answers = Answers(ids)
        host.fake.rpcResponder = { method, _ in
            guard method == "create_side_chat" else { return (true, "{}", nil) }
            return (true, #"{"threadId":"\#(answers.next())","title":"Side"}"#, nil)
        }
        return host
    }

    private func reads(_ host: Host) -> Int {
        host.frames("subscribe_cards").count { ($0["subId"] as? String)?.hasPrefix(sheetPageSubId(unique: "")) == true }
    }

    /// Runs the call while the host answers each read of the thread's group with the next page.
    private func reading<T: Sendable>(
        _ host: Host, _ parent: String, pages: [[[String: Any]]], node: String? = nil, _ call: @escaping @MainActor () async throws -> T
    ) async throws -> T {
        let before = reads(host)
        let result = Task { try await call() }
        for (index, cards) in pages.enumerated() {
            let request = try await host.sheetRequest(after: before + index)
            let page = try XCTUnwrap(request["projectPage"] as? [String: Any])
            XCTAssertEqual(page["groupKey"] as? String, "thread:" + parent)
            XCTAssertEqual(page["nodeId"] as? String, node)
            XCTAssertEqual(page["before"] as? String, index == 0 ? nil : "c\(index)")
            let isLast = index == pages.count - 1
            try await host.answer(request, cards: cards, before: isLast ? nil : "c\(index + 1)", remaining: isLast ? 0 : 1)
        }
        return try await result.value
    }

    /// Runs the call while the host refuses the read of the thread's group.
    private func refused<T: Sendable>(
        _ host: Host, _ message: String, code: String = "bad_frame", _ call: @escaping @MainActor () async throws -> T
    ) async throws -> T {
        let before = reads(host)
        let result = Task { try await call() }
        let request = try await host.sheetRequest(after: before)
        await host.emit(["type": "error", "subId": try XCTUnwrap(request["subId"]), "code": code, "message": message])
        return try await result.value
    }

    /// The end of the first answer of a connection.
    private static let caughtUp: [String: Any] = ["type": "cards_caught_up", "subId": "cards", "cursor": ["epoch": "e", "cardSeq": 1] as [String: Any]]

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

        let first = try await refused(host, "there is no such group") { try await self.open(host, navigator, from: main) }
        XCTAssertEqual(first, ref("s1"))
        try back(host, navigator, from: first, to: "main-a")
        XCTAssertEqual(navigator.path.last, .thread(.existing(main)))

        await host.emit(["type": "cards_changed", "cards": [sideChat("s1", of: "main-a", created: "2026-12-28T09:00:00Z", answer: "Yes")]])
        let again = try await open(host, navigator, from: main)
        XCTAssertEqual(again, first)
        XCTAssertEqual(starts(host), 1)
        XCTAssertEqual(reads(host), 1, "a side chat whose card is here needs no question")
    }

    func testAfterARestartTheConversationComesBackAndNotAnEmptySideChat() async throws {
        let host = try await connect()
        await host.emit(["type": "cards_changed", "cards": [Host.card("main-b")]])
        let found = try await reading(host, "main-b", pages: [
            [Host.card("child", launcher: "main-b"), sideChat("empty", of: "main-b", created: "2026-12-28T09:30:00Z")],
            [sideChat("talk", of: "main-b", created: "2026-12-28T09:00:00Z", answer: "Yes")],
        ]) { try await host.client.openSideChat(threadID: Host.scoped("main-b")) }
        XCTAssertEqual(found.id, Host.scoped("talk"))
        let shown = host.client.frames.liveThreads().map(\.id)
        XCTAssertTrue(shown.contains(Host.scoped("talk")), "its header needs the card")
        XCTAssertFalse(shown.contains(Host.scoped("child")))
        XCTAssertEqual(starts(host), 0)
    }

    func testAfterAReconnectTheHostSaysWhetherTheSideChatIsStillOpen() async throws {
        let host = try await connect(answering: ["fresh"])
        let id = Host.scoped("main-f"), talk = sideChat("talk", of: "main-f", created: "2026-12-28T09:00:00Z", answer: "Yes")
        await host.emit(["type": "cards_changed", "cards": [Host.card("main-f")]])
        let first = try await reading(host, "main-f", pages: [[talk]]) { try await host.client.openSideChat(threadID: id) }
        await host.goAway()
        let next = await host.connectAgain()
        await next.sayHello(Host.newHost)
        await next.emit(["type": "cards_changed", "subId": "cards", "cards": [Host.card("main-f")]])
        await next.emit(Self.caughtUp)
        XCTAssertFalse(host.client.frames.liveThreads().contains { $0.id == first.id }, "the first answer leaves it out")
        let again = try await reading(next, "main-f", pages: [[talk]]) { try await host.client.openSideChat(threadID: id) }
        XCTAssertEqual(again.id, first.id)
        XCTAssertEqual(starts(host), 0)

        await host.goAway()
        let last = await next.connectAgain()
        await last.sayHello(Host.newHost)
        // It was archived meanwhile. The first answer is not complete, so the phone still has its card.
        let afterItWasArchived = try await refused(last, "there is no such group") { try await host.client.openSideChat(threadID: id) }
        XCTAssertEqual(afterItWasArchived.id, Host.scoped("fresh"))
    }

    func testALinkedMachineThatIsTooOldToBeAskedStillOpensItsSideChats() async throws {
        let host = try await connect(answering: ["r1", "r2"])
        let id = HostScopedThreadID.format(environmentID: "node-old", threadID: "main-h")
        await host.emit(["type": "cards_changed", "cards": [Host.card("main-h", node: "node-old")]])
        func open() async throws -> String {
            let thread = try await refused(host, "Old Mac runs an older GOAT 2; update it to open its groups", code: "remote_outdated") {
                try await host.client.openSideChat(threadID: id)
            }
            return try host.client.resolveReadPageTarget(threadID: thread.id, machineID: nil).wireThreadID
        }
        let first = try await open()
        XCTAssertEqual(first, "r1")
        let again = try await open()
        XCTAssertEqual(again, "r1", "without its card nothing says that it is gone")
        XCTAssertEqual(starts(host), 1)
    }

    func testACardThatCameAfterThePageWasMadeStays() async throws {
        let host = try await connect()
        let id = Host.scoped("main-i")
        var old = sideChat("talk", of: "main-i", created: "2026-12-28T09:00:00Z", answer: "Old"), new = old
        old["appliedSeq"] = 3
        new["appliedSeq"] = 9
        new["latestAnswerExcerpt"] = "New"
        await host.emit(["type": "cards_changed", "cards": [Host.card("main-i"), new]])
        let found = try await reading(host, "main-i", pages: [[old]]) { try await host.client.openSideChat(threadID: id) }
        XCTAssertEqual(found.id, Host.scoped("talk"))
        XCTAssertEqual(host.client.frames.liveThreads().first { $0.id == found.id }?.previewText, "New")
    }

    func testWithoutAnAnswerNothingIsStarted() async throws {
        let host = try await connect()
        let id = Host.scoped("main-g")
        await host.emit(["type": "cards_changed", "cards": [Host.card("main-g")]])
        func assertItFails(_ note: String, _ call: () async throws -> ThreadSummary) async {
            do { _ = try await call(); XCTFail(note) } catch {}
        }
        await assertItFails("refused") { try await self.refused(host, "studio is offline or unreachable") { try await host.client.openSideChat(threadID: id) } }
        await host.goAway()
        await assertItFails("away") { try await host.client.openSideChat(threadID: id) }
        let next = await host.connectAgain()
        await assertItFails("no hello yet") { try await next.client.openSideChat(threadID: id) }
        XCTAssertEqual(starts(host), 0)
    }

    func testAnArchivedSideChatIsNotReopened() async throws {
        let host = try await connect(answering: ["fresh"])
        await host.emit(["type": "cards_changed", "cards": [Host.card("main-c")]])
        let opened = try await reading(host, "main-c", pages: [
            [sideChat("old", of: "main-c", created: "2026-12-28T09:00:00Z", answer: "Yes", archived: true)],
        ]) { try await host.client.openSideChat(threadID: Host.scoped("main-c")) }
        XCTAssertEqual(opened.id, Host.scoped("fresh"))
        XCTAssertEqual(starts(host), 1)
    }

    func testASideChatOnAnotherMachineComesBackThere() async throws {
        let host = try await connect(answering: ["r1"])
        let main = ref("main-d", on: "node-other"), navigator = navigator(at: main)
        await host.emit(["type": "cards_changed", "cards": [
            Host.card("main-d", node: "node-other"), sideChat("here", of: "main-d", created: "2026-12-28T09:30:00Z", answer: "Not this one"),
        ]])
        let opened = try await reading(host, "main-d", pages: [
            [sideChat("talk", of: "main-d", created: "2026-12-28T09:00:00Z", answer: "Yes", node: "node-other")],
        ], node: "node-other") { try await self.open(host, navigator, from: main) }
        let target = try host.client.resolveReadPageTarget(threadID: opened.threadId, machineID: opened.environmentId)
        XCTAssertEqual(target.wireThreadID, "talk")
        XCTAssertEqual(target.remoteMachineNodeID, "node-other")
        XCTAssertEqual(starts(host), 0)

        let started = try await host.client.startSideChat(threadID: main.threadId, prompt: "Which file?")
        let own = try host.client.resolveReadPageTarget(threadID: started.id, machineID: nil)
        XCTAssertEqual(own.remoteMachineNodeID, "node-other", "the machine of the main thread owns it")
    }

    func testTheCardsOfAnOlderHostAreEnough() async throws {
        let host = try await connect(answering: ["asked"], capabilities: ["launch_pages/1"])
        let id = Host.scoped("main-e")
        await host.emit(["type": "cards_changed", "cards": [
            Host.card("main-e"), sideChat("talk", of: "main-e", created: "2026-12-28T09:00:00Z", answer: "Yes"),
        ]])
        await host.emit(["type": "cards_caught_up", "cursor": ["epoch": "e", "cardSeq": 5]])
        let resumed = try await host.client.openSideChat(threadID: id)
        XCTAssertEqual(resumed.id, Host.scoped("talk"))
        let asked = try await host.client.startSideChat(threadID: id, prompt: "Which file?")
        XCTAssertEqual(asked.id, Host.scoped("asked"))
        let last = try await host.client.openSideChat(threadID: id)
        XCTAssertEqual(last.id, asked.id, "the one opened last")
        XCTAssertEqual(reads(host), 0)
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
}

private final class Answers: @unchecked Sendable {
    private let lock = NSLock()
    private var ids: [String]
    init(_ ids: [String]) { self.ids = ids }
    func next() -> String { lock.withLock { ids.isEmpty ? "extra" : ids.removeFirst() } }
}
