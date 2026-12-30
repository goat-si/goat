import XCTest
@testable import GoatMobileiOSCore

/// Build 26 lane I8 addendum: I-08, I-19, I-25, I-27 and I-28.
@MainActor
final class Build26InAppLinksTests: XCTestCase {
    private func url(_ text: String) throws -> URL { try XCTUnwrap(URL(string: text)) }

    private func makeWorkspace() async -> WorkspaceViewModel {
        let workspace = GoatAppRootView.makeWorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        await workspace.refresh()
        workspace.navigator.usesColumns = true
        return workspace
    }

    // MARK: - I-08 parsing

    func testForgeLinksOfEveryForgeAreRead() {
        func pr(_ host: String, _ repository: String, _ number: Int) -> ForgeWebLink { ForgeWebLink(kind: .pullRequest, host: host, repository: repository, number: number) }
        func issue(_ host: String, _ repository: String, _ number: Int) -> ForgeWebLink { ForgeWebLink(kind: .issue, host: host, repository: repository, number: number) }
        let cases: [(String, ForgeWebLink?)] = [
            ("https://github.com/goat-si/goat/pull/42", pr("github.com", "goat-si/goat", 42)),
            ("https://GitHub.com/goat-si/goat/pull/42/files#diff-1", pr("github.com", "goat-si/goat", 42)),
            ("https://github.com/goat-si/goat/issues/9?x=1", issue("github.com", "goat-si/goat", 9)),
            ("https://gitlab.com/group/sub/app/-/merge_requests/7/diffs", pr("gitlab.com", "group/sub/app", 7)),
            ("https://gitlab.com/group/sub/app/-/issues/8", issue("gitlab.com", "group/sub/app", 8)),
            ("https://gitlab.com/group/app/-/work_items/3", issue("gitlab.com", "group/app", 3)),
            ("https://git.example:3000/me/app/pulls/5", pr("git.example:3000", "me/app", 5)),
            ("https://git.example:3000/me/app/issues/6", issue("git.example:3000", "me/app", 6)),
            ("https://bitbucket.org/team/app/pull-requests/11", pr("bitbucket.org", "team/app", 11)),
            ("https://github.com/goat-si/goat", nil), ("https://github.com/goat-si/goat/pull/abc", nil),
            ("https://github.com/goat-si/goat/pull/0", nil), ("https://github.com/issues/4", nil),
            ("ftp://github.com/goat-si/goat/pull/4", nil), ("https://user:pw@github.com/a/b/pull/4", nil), ("nope", nil),
        ]
        for (text, expected) in cases { XCTAssertEqual(ForgeWebLink.parse(text), expected, text) }
    }

    // MARK: - I-08 destinations

    private let projects = [
        PullRequestProjectOption(environmentId: "studio", projectId: "p-web", name: "web", repositoryCanonicalKey: "github.com/goat-si/web"),
        PullRequestProjectOption(environmentId: "studio", projectId: "p-goat", name: "goat", repositoryCanonicalKey: "github.com/Goat-si/goat"),
        PullRequestProjectOption(environmentId: "laptop", projectId: "p-lab", name: "lab", repositoryCanonicalKey: "gitlab.com/group/lab"),
    ]

    private func machine(_ id: String, _ kind: ConnectionRouteKind, _ address: String) -> MachineSummary {
        MachineSummary(id: id, name: id.capitalized, transportLabel: "", status: .online, activeThreadCount: 0, routeKind: kind, hostAddress: address)
    }

    private func open(
        _ text: String, on environment: String? = "studio", project: String? = "p-web", inApp: Bool = true, draws: Bool = true
    ) -> InAppWebLinkDestination {
        InAppWebLinkOpener.destination(
            for: text, context: environment.map { InAppWebLinkContext(environmentID: $0, projectID: project, threadID: "thr") }, opensInApp: inApp,
            projects: projects,
            machines: [machine("studio", .directLAN, "192.168.1.42:47021"), machine("laptop", .penRelay, "wss://relay.goat.si"), machine("cloud", .directLAN, "203.0.113.9")],
            canDraw: { _ in draws }
        )
    }

    func testLocalhostMeansTheComputerTheLinkCameFrom() throws {
        XCTAssertEqual(open("http://localhost:3000/a?b=1#c"), .external(try url("http://192.168.1.42:3000/a?b=1#c")))
        XCTAssertEqual(open("http://127.0.0.1:5173/"), .external(try url("http://192.168.1.42:5173/")))
        XCTAssertEqual(open("http://localhost:3000", on: "laptop"), .unreachable(address: "localhost:3000", computer: "Laptop"), "only a relay reaches it")
        XCTAssertEqual(open("http://localhost:3000", on: "cloud"), .unreachable(address: "localhost:3000", computer: "Cloud"), "never a public address")
        for host in ["10.0.0.4", "172.20.1.1", "100.101.2.3", "studio.local", "studio.tail1.ts.net", "fd7a:115c::1", "studio"] {
            XCTAssertTrue(InAppWebLinkOpener.isPrivateNetwork(host), host)
        }
        for host in ["8.8.8.8", "172.32.0.1", "example.com", "2001:db8::1"] { XCTAssertFalse(InAppWebLinkOpener.isPrivateNetwork(host), host) }
    }

    // MARK: - I-19 thread links outside a feed

    func testALinkFromOutsideClosesAScreensOwnSheetAndIsNeverLost() async throws {
        let workspace = await makeWorkspace()
        let navigator = workspace.navigator
        let thread = try XCTUnwrap(workspace.threads.first { !$0.machineID.isEmpty })
        let route = GoatRoute.thread(.existing(GoatThreadRef(environmentId: thread.machineID, threadId: thread.id)))
        var closed: (@MainActor () -> Void)?
        navigator.closeLocalSheets = { closed = $0; return .closing }
        XCTAssertTrue(navigator.openFromOutside(.detail(route)))
        XCTAssertTrue(navigator.path.isEmpty)
        closed?()
        XCTAssertEqual(navigator.path, [route])

        closed = nil
        XCTAssertTrue(navigator.openFromOutside(.shareHandoff(id: nil)))
        XCTAssertNil(closed, "a share waits for the root and covers nothing")
        _ = PendingIncomingShareHandoffStore.shared.takePending()

        navigator.path = []
        navigator.closeLocalSheets = { _ in .refused }
        XCTAssertFalse(navigator.openLinkedThread(GoatThreadRef(environmentId: thread.machineID, threadId: thread.id)))
        XCTAssertTrue(navigator.path.isEmpty, "an unsaved form keeps its sheet")
        XCTAssertTrue(navigator.openFromOutside(.detail(route)))
        XCTAssertEqual(navigator.path, [route])
    }

    // MARK: - I-25 decision pushes

    func testADecisionPushOpensItsThreadOnItsComputer() {
        let thread = GoatDeepLink.detail(.thread(.existing(GoatThreadRef(environmentId: "mac-studio", threadId: "mac-studio::thr-42"))))
        for kind in ["decision", "decision_request", "needs_approval"] {
            XCTAssertEqual(
                GoatDeepLink.fromNotificationUserInfo(["kind": kind, "decisionId": "d-1", "machineId": "mac-studio", "threadId": "thr-42"]), thread, kind
            )
        }
        XCTAssertEqual(GoatDeepLink.fromNotificationUserInfo(["kind": "decision", "decisionId": "d-1", "machineId": "mac-studio"]), .route(.decisions))
    }

    // MARK: - I-27 and I-28 links

    func testARepositoryWithEncodedSlashesOpensItsPullRequest() throws {
        let expected = GoatDeepLink.detail(.pullRequest(environmentId: "env 1", projectId: "p1", repository: "group/sub/app", number: 7))
        XCTAssertEqual(GoatDeepLink.parse(try url("goat2://pull-requests/env%201/p1/group%2Fsub%2Fapp/7")), expected)
        XCTAssertEqual(GoatDeepLink.parse(try url("https://app.trygoat.ai/pull-requests/env%201/p1/group%2Fsub%2Fapp/7")), expected)
        XCTAssertNil(GoatDeepLink.parse(try url("https://app.trygoat.ai/pull-requests/e/p/..%2F..%2Fapp/7")), "a climb out stays refused")
        XCTAssertEqual(
            GoatDeepLink.parse(try url("goat2://threads/env-1/a%25b")),
            .detail(.thread(.existing(GoatThreadRef(environmentId: "env-1", threadId: "a%b"))))
        )
    }

    /// Rust `links/parser.rs` refuses any segment with an encoded slash, and it only runs on a device.
    func testRustChecksANestedRepositoryLinkWithoutItsSlashes() throws {
        func checked(_ text: String) throws -> String { GoatDeepLink.urlForCoreCheck(try url(text)).absoluteString }
        XCTAssertEqual(try checked("goat2://pull-requests/env%201/p1/group%2Fsub%2fapp/7?x=1"), "goat2://pull-requests/env%201/p1/group-sub-app/7?x=1")
        for text in [
            "goat2://pull-requests/e/p/..%2F..%2Fapp/7", "goat2://pull-requests/e/p/a%2F%2Fapp/7", "goat2://pull-requests/e%2Fx/p/app/7",
            "goat2://pull-requests/e/p/app/7", "goat2://threads/e/a%2Fb", "goat2://approve/e/p/a%2Fb/7",
        ] {
            XCTAssertEqual(try checked(text), text, "Rust sees the link as it came")
        }
    }
}
