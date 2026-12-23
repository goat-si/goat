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

    func testPullRequestAndIssueLinksOpenInTheProjectOfTheirRepository() throws {
        let link = "https://github.com/goat-si/goat/pull/42/files"
        XCTAssertEqual(open(link), .inApp(.pullRequest(
            environmentId: "studio", projectId: "p-goat", repository: "goat-si/goat", number: 42, host: "github.com", threadId: "thr", navigationUrl: link
        )))
        let issue = "https://github.com/goat-si/goat/issues/9"
        XCTAssertEqual(open(issue), .inApp(.issueDetail(
            environmentID: "studio", projectID: "p-goat", host: "github.com", repository: "goat-si/goat", number: 9, navigationURL: issue
        )))
        // Another repository on the same forge borrows the source project's sign-in.
        guard case .inApp(.pullRequest(_, let project, _, _, _, _, _)) = open("https://github.com/other/repo/pull/1") else { return XCTFail("not in the app") }
        XCTAssertEqual(project, "p-web")
    }

    func testLinksTheComputerCannotShowOpenInTheBrowser() throws {
        let link = "https://github.com/goat-si/goat/pull/42"
        XCTAssertEqual(open(link, inApp: false), .external(try url(link)), "the person turned in-app links off")
        XCTAssertEqual(open(link, draws: false), .external(try url(link)))
        XCTAssertEqual(open(link, on: nil), .external(try url(link)))
        XCTAssertEqual(open(link, on: "laptop", project: "p-lab"), .external(try url(link)), "that computer only knows GitLab")
        XCTAssertEqual(open("https://example.com/docs"), .external(try url("https://example.com/docs")))
        XCTAssertEqual(open("javascript:alert(1)"), .refused)
        XCTAssertEqual(open("https://user:pw@example.com"), .refused)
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

    func testInAppPullRequestLinksAreOnByDefaultAndSavedUnderWebsName() {
        XCTAssertTrue(SettingsPreferenceDocument().resolvedPullRequestLinksOpenInApp)
        let off = SettingsPreferenceDocument(jsonObject: ["pullRequestLinksOpenInApp": false])
        XCTAssertFalse(off.resolvedPullRequestLinksOpenInApp)
        XCTAssertEqual(off.merged(into: [:])["pullRequestLinksOpenInApp"] as? Bool, false)
    }

    func testTheWorkspaceOpensALinkAndExplainsOneItCannot() async throws {
        let workspace = await makeWorkspace()
        let relayed = try XCTUnwrap(workspace.machines.first { $0.routeKind == .penRelay })
        var external: [URL] = []
        XCTAssertTrue(workspace.openWebLink(try url("https://example.com/x")) { external.append($0) })
        XCTAssertEqual(external, [try url("https://example.com/x")])
        XCTAssertTrue(workspace.openWebLink(try url("http://localhost:3000"), context: InAppWebLinkContext(environmentID: relayed.id)) { external.append($0) })
        XCTAssertEqual(external.count, 1)
        XCTAssertEqual(workspace.navigator.linkAlert, .unreachable(address: "localhost:3000", computer: relayed.name))
        XCTAssertFalse(workspace.openWebLink(try url("goat2://inbox")) { external.append($0) })

        let text = "https://github.com/goat-si/goat/pull/42"
        let context = InAppWebLinkContext(environmentID: relayed.id, projectID: "p")
        XCTAssertTrue(workspace.openWebLink(try url(text), context: context) { external.append($0) })
        XCTAssertEqual(workspace.navigator.path.last?.name, .pullRequest)
        XCTAssertEqual(workspace.webLinkContext, InAppWebLinkContext(environmentID: relayed.id, projectID: "p"))
        XCTAssertEqual(external.count, 1)
    }

    func testAnIssueRouteIsRegisteredOnlyForAProjectTheComputerHas() async {
        let workspace = await makeWorkspace()
        let route = GoatRoute.issueDetail(environmentID: "none", projectID: "none", host: "github.com", repository: "a/b", number: 1, navigationURL: nil)
        XCTAssertEqual(route.name, .issueDetail)
        XCTAssertEqual(route.presentation, .card)
        XCTAssertTrue(workspace.navigator.registry.isRegistered(.issueDetail))
        XCTAssertFalse(workspace.navigator.registry.canDraw(route), "without its folder the link goes to the browser")
    }

    // MARK: - I-19 thread links outside a feed

    func testAThreadLinkInAnyScreenOpensTheThreadAndLeavesASheetThatCoversIt() async throws {
        let workspace = await makeWorkspace()
        let thread = try XCTUnwrap(workspace.threads.first { !$0.machineID.isEmpty })
        workspace.navigator.selectDetail(.pullRequest(environmentId: thread.machineID, projectId: "p", repository: "a/b", number: 1))
        XCTAssertTrue(workspace.openThreadReference(thread.id))
        XCTAssertEqual(workspace.selectedThreadID, thread.id)
        XCTAssertEqual(workspace.navigator.path.count, 2, "Back returns to the pull request")

        let ref = try XCTUnwrap(workspace.selectedThreadRef)
        XCTAssertTrue(workspace.navigator.navigate(.gitOverview(ref)))
        XCTAssertEqual(workspace.navigator.presentations.count, 1)
        XCTAssertTrue(workspace.openThreadReference(thread.id))
        XCTAssertEqual(workspace.navigator.presentations.count, 0)
    }

    func testALinkInAScreensOwnSheetOpensOnceThatSheetHasClosed() async throws {
        let workspace = await makeWorkspace()
        let thread = try XCTUnwrap(workspace.threads.first { !$0.machineID.isEmpty })
        workspace.navigator.selectDetail(.pullRequest(environmentId: thread.machineID, projectId: "p", repository: "a/b", number: 1))
        var closed: (@MainActor () -> Void)?
        workspace.navigator.closeLocalSheets = { closed = $0; return .closing }
        XCTAssertTrue(workspace.openThreadReference(thread.id))
        XCTAssertEqual(workspace.navigator.path.count, 1, "a page pushed now would lie under the sheet")
        workspace.navigator.closeLocalSheets = { _ in .none }
        closed?()
        XCTAssertEqual(workspace.selectedThreadID, thread.id)
        workspace.navigator.closeLocalSheets = { closed = $0; return .closing }

        closed = nil
        XCTAssertTrue(workspace.openWebLink(try url("http://localhost:3000"), context: InAppWebLinkContext(environmentID: "none")) { _ in })
        XCTAssertNil(closed, "the browser covers a sheet by itself")
        workspace.navigator.closeLocalSheets = { _ in .none }
        XCTAssertTrue(workspace.openThreadReference(thread.id), "without such a sheet it opens at once")
    }

    /// A subagent's transcript keeps the feed's own link handler, which opens through the navigator.
    func testAThreadOpenedThroughTheNavigatorWaitsForAScreensOwnSheetToo() async throws {
        let workspace = await makeWorkspace()
        let thread = try XCTUnwrap(workspace.threads.first { !$0.machineID.isEmpty })
        let ref = GoatThreadRef(environmentId: thread.machineID, threadId: thread.id)
        var closed: (@MainActor () -> Void)?
        workspace.navigator.closeLocalSheets = { closed = $0; return .closing }
        XCTAssertTrue(workspace.navigator.openLinkedThread(ref))
        XCTAssertTrue(workspace.navigator.path.isEmpty)
        closed?()
        XCTAssertEqual(workspace.navigator.path, [.thread(.existing(ref))])
    }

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

    func testANotificationLinkOpensInOneWindow() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let source = try String(contentsOf: root.appendingPathComponent("Sources/App/GoatAppRootView.swift"), encoding: .utf8)
        XCTAssertFalse(source.contains("userInfo?[\"link\"]"))
    }

    func testAThreadBehindThePageUnderASheetComesToTheFront() async throws {
        let workspace = await makeWorkspace()
        let thread = try XCTUnwrap(workspace.threads.first { !$0.machineID.isEmpty })
        XCTAssertTrue(workspace.openThreadReference(thread.id))
        let ref = try XCTUnwrap(workspace.selectedThreadRef)
        XCTAssertTrue(workspace.navigator.navigate(.pullRequest(environmentId: thread.machineID, projectId: "p", repository: "a/b", number: 1)))
        XCTAssertTrue(workspace.navigator.navigate(.gitOverview(ref)))
        XCTAssertTrue(workspace.openThreadReference(thread.id))
        XCTAssertTrue(workspace.navigator.presentations.isEmpty)
        XCTAssertEqual(workspace.navigator.path.last, .thread(.existing(ref)))
    }

    func testBeforeProjectsArriveOnlyAKnownForgeOpensInTheApp() {
        let context = InAppWebLinkContext(environmentID: "e", projectID: "p")
        func project(_ host: String) -> String? {
            InAppWebLinkOpener.projectID(for: ForgeWebLink(kind: .pullRequest, host: host, repository: "a/b", number: 1), context: context, projects: [])
        }
        XCTAssertEqual(project("github.com"), "p")
        XCTAssertNil(project("example.com"))
    }

    func testTheRootGivesEveryScreenTheLinkOpeners() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        func source(_ path: String) throws -> String { try String(contentsOf: root.appendingPathComponent(path), encoding: .utf8) }
        XCTAssertTrue(try source("Sources/App/GoatAppRootView.swift").contains(".modifier(GoatInAppLinks(workspace:"))
        let links = try source("Sources/Navigation/InAppWebLinkOpener.swift")
        XCTAssertTrue(links.contains(".environment(\\.goatOpenThreadReference"))
        XCTAssertTrue(links.contains(".environment(\\.goatOpenWebLink"))
        XCTAssertTrue(try source("Sources/Navigation/GoatNavigationHost.swift").contains("GoatLinkAlertModifier("))
    }

    func testLinkAlertsAreTranslated() {
        for alert in [GoatLinkAlert.ambiguousThread, .noPage, .unreachable(address: "localhost:3000", computer: "Studio")] {
            let locales = GoatSupportedLocale.allCases.map { Locale(identifier: $0.rawValue) }
            XCTAssertEqual(Set(locales.map { alert.title(locale: $0) }).count, locales.count)
            XCTAssertEqual(Set(locales.map { alert.message(locale: $0) }).count, locales.count)
        }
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

    func testAThreadLinkThatNamesItsMachineOpensThere() throws {
        func thread(_ machine: String, _ id: String) -> GoatDeepLink { .detail(.thread(.existing(GoatThreadRef(environmentId: machine, threadId: id)))) }
        XCTAssertEqual(GoatDeepLink.parse(try url("goat2://threads/thr_1?machine=node%3Ab")), thread("node:b", "thr_1"))
        XCTAssertEqual(GoatDeepLink.parse(try url("https://app.trygoat.ai/threads/thr_2?machine=n")), thread("n", "thr_2"))
        XCTAssertEqual(GoatDeepLink.parse(try url("goat2://threads/env-1/a%25b?machine=node%3Ab")), thread("node:b", "a%b"))
        XCTAssertEqual(GoatDeepLink.parse(try url("goat2://threads/thr_1")), .tab(.threads), "a bare id names no computer")
        XCTAssertEqual(GoatDeepLink.parse(try url("goat2://threads/thr_1?machine=")), .tab(.threads))
        for bad in ["a%2F..%2Fb", "..", ".", "a%5Cb", "a%20b"] {
            XCTAssertEqual(GoatDeepLink.parse(try url("goat2://threads/thr_1?machine=\(bad)")), .tab(.threads), bad)
        }
        XCTAssertNil(GoatDeepLink.parse(try url("https://app.trygoat.ai/threads/env/a%2Fb")), "an id is one segment")
        XCTAssertNil(GoatDeepLink.parse(try url("https://app.trygoat.ai/pull-requests/e%2Fx/p/app/7")))
        XCTAssertTrue(GoatDeepLink.namesMachine(try url("goat2://threads/thr_1?machine=node%3Ab")))
        XCTAssertFalse(GoatDeepLink.namesMachine(try url("goat2://threads/env/thr_1")))
    }
}
