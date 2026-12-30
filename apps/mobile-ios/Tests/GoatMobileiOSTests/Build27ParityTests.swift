import XCTest
@testable import GoatMobileiOSCore

final class SendableBox<Value: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: Value
    init(_ value: Value) { stored = value }
    var value: Value { get { lock.withLock { stored } } set { lock.withLock { stored = newValue } } }
}

/// Build 27: gaps against Android (audit Part 3).
@MainActor
final class Build27ParityTests: XCTestCase {
    // MARK: P3-A7

    private func open(_ link: String) -> InAppWebLinkDestination {
        InAppWebLinkOpener.destination(for: link, context: nil, opensInApp: true, projects: [], machines: [], canDraw: { _ in true })
    }

    func testAMessageOpensNoWebLinkThatPairsSignsInDecidesOrConfirms() {
        let pages = [
            "pair?code=abc", "pair", "approve/123", "web-login?token=x", "mesh-join/abc", "decisions", "connections/new",
            "settings/environment-new", "threads/env-1/thr-1/git-confirm?confirmAction=push", "oauth/callback?code=1", "settings/auth",
        ]
        for page in pages {
            for host in ["https://goat.si", "http://goat.si", "https://app.trygoat.ai", "https://GOAT.si:443", "https://goat.si."] {
                XCTAssertEqual(open("\(host)/\(page)"), .refused, "\(host)/\(page)")
            }
        }
        XCTAssertEqual(open("https://user:pw@goat.si/pair?code=abc"), .refused)
        XCTAssertEqual(open("https://goat.si//pair?code=abc"), .refused)
        XCTAssertEqual(open("https://goat.si/%70air?code=abc"), .refused)
        for link in ["https://pair.goat.si/?pen=abc", "https://goat2.app/pair?pen=abc"] { XCTAssertEqual(open(link), .refused, link) }
        for hidden in ["./pair?code=abc", "x/../pair?code=abc", "%2e/pair?code=abc", "x/%2E%2e/approve/1", "../web-login?token=x", "threads/env-1/x/../thr-1/git-confirm",
                       "pair//..?code=abc", "pair/x%2f../..?code=abc", "pair/x%5c../..?code=abc", "approve//../", "x%2f..%2fpair", "x/--/approve", "threads/env-1//thr-1/git-confirm", "expo-sharing"] {
            XCTAssertEqual(open("https://goat.si/\(hidden)"), .refused, hidden)
        }
    }

    func testOtherWebLinksStillOpen() {
        for link in ["https://goat.si", "https://goat.si/?from=chat", "https://goat2.app", "https://goat.si/blog/pairing", "https://goat.si/pair/../blog", "https://example.com/pair?code=abc", "https://github.com/a/b/pull/3", "https://goat.si/threads/env-1/thr-1"] {
            guard case .external = open(link) else { XCTFail("\(link) is refused"); continue }
        }
    }

    // MARK: P3-A2

    private func projects(_ answer: @escaping @Sendable (String, String) -> PagedLog.Answer) async throws -> (SlowNetHost, LiveProjectsManagerClient) {
        let host = try await SlowNetHost()
        host.bridge.inner.rpcStructuredResponder = { answer($0, $1) }
        return (host, LiveProjectsManagerClient(client: host.client))
    }

    func testALiveComputerOffersNewProject() async throws {
        let (host, client) = try await projects { method, _ in
            method == "create_project"
                ? (true, #"{"projectCreated":{"project":{"id":"p1","title":"Notes","workspaceRoot":"/Users/me/Notes"}}}"#, nil, nil) : (true, "{}", nil, nil)
        }
        let environments = try await client.loadEnvironments(), computer = try XCTUnwrap(environments.first)
        let row = try XCTUnwrap(addProjectSourceRows(for: computer).first { $0.kind == .newProject }, "the row shows")
        XCTAssertTrue(row.isEnabled)
        _ = try await client.createNewProject(environmentID: "env-1", name: " Notes ")
        let sent = try XCTUnwrap(host.bridge.inner.recordedRPCs.last { $0.method == "create_project" })
        XCTAssertEqual(LiveGoatCoreClientProjections.parseJSONObject(sent.paramsJSON) as? [String: String], ["title": "Notes"], "a title and nothing else")
        XCTAssertNil(computerWithoutNewProject(computer).first { $0.kind == .newProject }, "an offline computer offers none")
    }

    private func computerWithoutNewProject(_ computer: AddProjectEnvironment) -> [AddProjectSourceRow] {
        var offline = computer
        offline.createsByTitle = false
        return addProjectSourceRows(for: offline)
    }

    func testANewProjectWhoseAnswerGotLostIsAskedForUnderTheSameID() async throws {
        let answers = SendableBox(0)
        let (host, client) = try await projects { method, _ in
            guard method == "create_project" else { return (true, "{}", nil, nil) }
            answers.value += 1
            return answers.value == 1 ? (false, nil, nil, "RPC 'create_project' timed out after 10 s") : (true, #"{"projectCreated":{"project":{"id":"p1"}}}"#, nil, nil)
        }
        let name = "Lost \(UUID().uuidString)"
        do {
            _ = try await client.createNewProject(environmentID: "env-1", name: name)
            XCTFail("the first answer is lost")
        } catch {}
        _ = try await client.createNewProject(environmentID: "env-1", name: name)
        _ = try await client.createNewProject(environmentID: "env-1", name: name)
        let ids = host.bridge.inner.recordedRPCs.filter { $0.method == "create_project" }.map(\.clientRequestID)
        XCTAssertEqual(ids.count, 3)
        XCTAssertEqual(ids[0], ids[1], "the repeat makes no second project")
        XCTAssertNotEqual(ids[1], ids[2], "a new one after an answer")
    }

    func testTheSignedInAccountCanPublish() async throws {
        let ready = #"{"forgeProviders":[{"kind":"github","status":"available","publishAuth":{"status":"authenticated","account":"jun"}}]}"#
        let (host, client) = try await projects { method, _ in (true, method == "forge_providers" ? ready : "{}", nil, nil) }
        let targets = try await client.newProjectPublishTargets(environmentID: "env-1")
        XCTAssertEqual(targets, [NewProjectPublishTarget(id: "github", label: "GitHub", owner: "jun")])
        let (otherHost, signedOut) = try await projects { _, _ in (true, #"{"forgeProviders":[{"kind":"github","status":"available","publishAuth":{"status":"unauthenticated"}}]}"#, nil, nil) }
        let none = try await signedOut.newProjectPublishTargets(environmentID: "env-1")
        XCTAssertEqual(none, [])
        withExtendedLifetime((host, otherHost)) {}
    }

    // MARK: P3-B3

    func testAFullMiBIsReadableOffline() {
        let cache = ArtifactPersistentCache(backend: InMemoryArtifactKVBackend()), now: Int64 = 1_760_000_000_000
        func write(_ id: String, _ text: String) -> Bool {
            cache.writeText(environmentID: "e", artifactID: id, versionID: "v1", contentSha256: id, text: text, nowMs: now)
        }
        func read(_ id: String) -> String? { cache.readText(environmentID: "e", artifactID: id, versionID: "v1", contentSha256: id, nowMs: now)?.value }
        // Quotes, slashes and line breaks make the stored JSON longer than the text.
        let text = String(String(repeating: "\"a/b\"\n", count: 200_000).prefix(1_024 * 1_024))
        XCTAssertEqual(text.utf8.count, 1_024 * 1_024)
        XCTAssertTrue(write("big", text))
        XCTAssertEqual(read("big"), text)
        XCTAssertFalse(write("bigger", text + "x"))
        XCTAssertTrue(write("small", "hello"))
        XCTAssertNil(read("big"), "the total for one computer stays 1 MiB")
        XCTAssertEqual(read("small"), "hello")
    }

    // MARK: Part 1, through the wrapper the app uses

    func testTheRequestIDReachesTheHostThroughTheAppsClient() async throws {
        let host = try await SlowNetHost()
        host.bridge.inner.rpcStructuredResponder = { method, _ in (true, method == "send_input" ? #"{"inputId":"in-1"}"# : "{}", nil, nil) }
        let app = ForwardingToHost(host: host.client)
        let result = try await app.dispatchMessage(
            threadID: SlowNetHost.threadID, text: "Hi", attachments: [], configuration: nil, dispatchMode: .auto, clientRequestID: "request-1"
        )
        XCTAssertEqual(result.message.id, "in-1")
        XCTAssertEqual(host.bridge.inner.recordedRPCs.last { $0.method == "send_input" }?.clientRequestID, "request-1")
    }
}

/// Forwards as `CutoverGatedGoatCoreClient` and `DeferredLiveGoatCoreClient` do.
private struct ForwardingToHost: GoatCoreClientForwarding {
    let host: LiveGoatCoreClient
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { host }
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { host }
}
