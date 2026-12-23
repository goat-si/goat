import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 26 central integration: every screen's links meet in one opener, and the links Rust allows (#7101) open in the app.
@MainActor
final class Build26IntegrationLinksTests: XCTestCase {
    private typealias Support = Build22GitWorktreesFilesTests
    private let issueLink = "https://github.com/goat-si/goat/issues/9"

    private func url(_ text: String) throws -> URL { try XCTUnwrap(URL(string: text), text) }

    /// A paired computer with one project, behind the app's own destinations.
    private func makeWorkspace() async throws -> WorkspaceViewModel {
        let (client, bridge, socket) = try await Support.makeClient()
        bridge.emitInboundFrame(environmentID: "env-1", socketID: socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "projects",
            "projects": [[
                "id": "p-goat", "title": "goat", "workspaceRoot": "/w/goat", "isGitRepository": true, "repositoryIdentity": "github.com/goat-si/goat",
            ] as [String: Any]],
        ]))
        await client.waitForDrainIdle()
        let workspace = GoatAppRootView.makeWorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()
        workspace.navigator.usesColumns = true
        XCTAssertEqual(client.availableIssueProjects().map(\.projectId), ["p-goat"])
        return workspace
    }

    private func issueRoute(thread: String? = nil) -> GoatRoute {
        .issueDetail(
            environmentID: "env-1", projectID: "p-goat", host: "github.com", repository: "goat-si/goat", number: 9, navigationURL: issueLink,
            threadID: thread
        )
    }

    // MARK: - Links into the app, as crates/goat2-client-markdown/src/links/tests.rs

    private let allowed = [
        "threads", "threads/env-1/thr-9", "threads/env%201/thr-9?message=m1#x", "bots/env-1/bot-1", "inbox?filter=approvals", "library",
        "decisions/env-1/req-1", "handoffs/env-1/ho-1?threadId=thr-5", "artifact/env-1/a1", "notes/env-1/folder%2Fnote.md",
        "pull-requests/env-1/p1/owner%2Fname/7", "settings", "settings/usage?tab=limits", "settings/account", "new?prompt=hello",
    ]
    private let blocked = [
        "", "/", "pair", "pair?pen=abc&relay=wss%3A%2F%2Fevil.example", "PAIR?pen=abc", "p%61ir?pen=abc", "/pair?pen=abc", "connect/join?token=t",
        "connections/new?pen=abc", "settings/environment-new?pen=abc", "settings//environment-new", "settings/environment%2Dnew",
        "Settings/Environment-New", "settings/account/delete", "settings/account/delete%2F", "settings/account%2Fdelete",
        "settings/%2Faccount/delete", "settings/account/delete%252F", "settings/environment-new%20?pen=abc", "settings/environment-new/x",
        "threads/env-1/thr-1/git-confirm?confirmAction=push", "threads/env-1/thr-1/Git%2DConfirm%2F?confirmAction=push",
        "threads/env-1/x%25/git%252Dconfirm?confirmAction=push", "settings/auth", "settings/waitlist", "approve/req-1", "mesh-join/token-1",
        "web-login/sess-1", "oauth/callback?state=1", "share-handoff?id=1", "issues", "unknown/route", "threads@evil.example/env-1/thr-1",
        "threads:8443/env-1/thr-1", "threads.evil.example/x", "threads/../pair?pen=abc", "threads/%2e%2e/pair", "threads/%252e%252e/pair",
        "threads/..%2fpair", "threads/env-1/a%5Cb",
    ]

    func testAMessageLinkOpensOnlyPlacesInTheApp() throws {
        for scheme in ["goat2", "goat", "GOAT2"] {
            for path in allowed {
                let link = "\(scheme)://\(path)"
                XCTAssertEqual(RustRichMarkdownBridge.classifyMarkdownLink(link), .context(href: link), link)
                XCTAssertEqual(ThreadInlineMarkdownRenderer.resolveOpenURL(try url(link), handler: nil), .fallbackToSystemURL(try url(link)), link)
                XCTAssertNotNil(GoatAppLink.destination(of: try url(link)), "\(link) is drawn as a link")
            }
            for path in blocked {
                let link = "\(scheme)://\(path)"
                guard case .blocked = RustRichMarkdownBridge.classifyMarkdownLink(link) else { XCTFail(link); continue }
                guard let target = URL(string: link) else { continue }
                XCTAssertEqual(ThreadInlineMarkdownRenderer.resolveOpenURL(target, handler: nil), .discarded, link)
                XCTAssertNil(GoatAppLink.destination(of: target), link)
            }
        }
        for link in ["goat2:threads/env-1/thr-1", "goat2:/threads/env-1/thr-1", "goat3://threads/env-1/thr-1", "goat2-approve://threads/env-1/thr-1"] {
            XCTAssertEqual(ThreadInlineMarkdownRenderer.resolveOpenURL(try url(link), handler: nil), .discarded, link)
        }
    }

    func testASentMentionOpensItsThread() throws {
        for (link, id) in [
            ("thread:thr_a", "thr_a"), ("THREAD:thr_a", "thr_a"), ("thread:thr_%28c%29", "thr_(c)"), ("thread:thr%255Fa", "thr%5Fa"), ("thread:1234567890", "1234567890"),
            ("thread:mac-studio:thr_a", "goat2-remote:mac-studio:thr_a"), ("thread:node%3A1:thr_a", "goat2-remote:node%3A1:thr_a"),
        ] {
            XCTAssertEqual(RustRichMarkdownBridge.classifyMarkdownLink(link), .thread(threadID: id), link)
            var opened: [String] = []
            XCTAssertEqual(ThreadInlineMarkdownRenderer.resolveOpenURL(try url(link)) { opened.append($0) }, .handledInternally(threadID: id), link)
            XCTAssertEqual(opened, [id], link)
        }
        for link in ["thread:", "thread::thr_a", "thread:node:", "thread:a:b:c", "thread:..", "thread:%2e%2e", "thread:node:%2e%2e", "thread:a/b",
                     "thread:a%2Fb", "thread:a%252Fb", "thread:a%5Cb", "thread:a%0Ab", "thread:a?b", "thread:a#b", "thread://thr_a",
                     "thread:goat-thread://v1/thr_a", "thread:javascript:alert(1)//"] {
            guard case .blocked = RustRichMarkdownBridge.classifyMarkdownLink(link) else { XCTFail(link); continue }
            guard let target = URL(string: link) else { continue }
            XCTAssertEqual(ThreadInlineMarkdownRenderer.resolveOpenURL(target) { _ in XCTFail(link) }, .discarded, link)
        }
    }

    func testAReplyShowsTheseLinksAndNoPairingLink() {
        XCTAssertEqual(InlineMarkdownParser.parse("[a thread](goat2://threads/env-1/thr-9)"), [.link(label: "a thread", urlString: "goat2://threads/env-1/thr-9")])
        XCTAssertEqual(InlineMarkdownParser.parse("[Fix login](thread:thr_a)"), [.threadReference(label: "Fix login", urlString: "goat-thread://v1/thr_a")])
        XCTAssertEqual(InlineMarkdownParser.parse("[Pair](goat2://pair?pen=abc)"), [.text("Pair")])
    }

    // MARK: - Opening

    func testAnAppLinkOpensInThisAppWhateverSchemeTheBuildRegisters() async throws {
        let workspace = try await makeWorkspace()
        workspace.navigator.linkSchemes = ["goat2-native-dev"]
        var external: [URL] = []
        func open(_ text: String) throws -> Bool { workspace.openLink(try url(text), context: nil) { external.append($0) } }

        XCTAssertTrue(try open(issueLink + "?nothing=here"))
        let before = workspace.navigator.path
        for link in ["goat2://pair?pen=abc&relay=wss%3A%2F%2Fevil.example", "goat2://approve/req-1", "goat2://settings/account/delete"] {
            XCTAssertTrue(try open(link), "the system must not get it either")
            XCTAssertEqual(workspace.navigator.path, before, link)
            XCTAssertTrue(workspace.navigator.presentations.isEmpty, link)
            XCTAssertEqual(workspace.navigator.linkAlert, .noPage, link)
            workspace.navigator.linkAlert = nil
        }
        external = []
        XCTAssertTrue(try open("goat2://threads/env-1/thr-9"))
        XCTAssertEqual(workspace.navigator.path.last, .thread(.existing(GoatThreadRef(environmentId: "env-1", threadId: "env-1::thr-9"))))
        let depth = workspace.navigator.path.count
        XCTAssertTrue(try open("goat2://threads/env-1/thr-9"))
        XCTAssertEqual(workspace.navigator.path.count, depth, "a link to the open thread opens no second page of it")

        XCTAssertTrue(try open("goat2://artifact/env-1/a1"))
        guard case .artifactViewer(let artifact)? = workspace.navigator.path.last else { return XCTFail("no artifact") }
        XCTAssertEqual([artifact["environmentId"], artifact["artifactId"]], ["env-1", "a1"])
        XCTAssertNil(workspace.navigator.linkAlert)
        XCTAssertTrue(try open("goat2://media/env-1/x/y"))
        XCTAssertEqual(workspace.navigator.linkAlert, .noPage, "a tap is never silent")
        workspace.navigator.linkAlert = nil
        XCTAssertTrue(try open("goat://inbox"))
        XCTAssertEqual(workspace.navigator.selectedTab, .inbox)
        XCTAssertEqual(external, [])
    }

    func testALinkWithANameTwoComputersShareAsksInsteadOfGuessing() async throws {
        func machine(_ id: String, _ name: String) -> MachineSummary {
            MachineSummary(id: id, name: name, transportLabel: "", status: .online, activeThreadCount: 0, routeKind: .directLAN, hostAddress: "")
        }
        let machines = [machine("env-1", "Book"), machine("env-2", "Book"), machine("env-3", "Studio")]
        let client = PreviewGoatCoreClient(snapshot: WorkspaceSnapshot(
            accountInitials: "J", activeMachine: machines[0], machines: machines, bots: [], threads: [], inboxItems: [], librarySections: []
        ), page2Threads: [], messagesByThreadID: [:])
        let workspace = GoatAppRootView.makeWorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()
        XCTAssertTrue(workspace.openLink(try url("goat2://threads/Book/thr-9"), context: nil) { _ in })
        XCTAssertEqual(workspace.navigator.linkAlert, .ambiguousThread)
        XCTAssertTrue(workspace.navigator.path.isEmpty)
        workspace.navigator.linkAlert = nil
        XCTAssertTrue(workspace.openLink(try url("goat2://threads/Studio/thr-9"), context: nil) { _ in })
        XCTAssertNil(workspace.navigator.linkAlert)
        XCTAssertEqual(workspace.navigator.path.last?.threadRef?.environmentId, "env-3")
    }

    private struct LinkProbe: View {
        @Environment(\.openURL) private var openURL
        let capture: (OpenURLAction) -> Void
        var body: some View {
            capture(openURL)
            return Color.black.frame(width: 4, height: 4)
        }
    }

    /// Taps a link in content that has the app's root openers around it.
    private func tap(_ link: String, in workspace: WorkspaceViewModel, _ wrap: (LinkProbe) -> some View) throws {
        var action: OpenURLAction?
        let view = wrap(LinkProbe { action = $0 }).environment(workspace.navigator).modifier(GoatInAppLinks(workspace: workspace))
        XCTAssertNotNil(ImageRenderer(content: view).cgImage)
        try XCTUnwrap(action)(try url(link))
    }

    func testAnIssueLinkOpensTheIssuePageFromEveryScreen() async throws {
        var workspace = try await makeWorkspace()
        let chat = ThreadDetailViewModel(threadID: "thr-1", machineID: "env-1", client: workspace.client)
        try tap(issueLink, in: workspace) { $0.modifier(ThreadForgeLinksModifier(viewModel: chat, destinations: .none, projectID: "p-goat")) }
        XCTAssertEqual(workspace.navigator.path.last, issueRoute(thread: "thr-1"), "conversation")

        workspace = try await makeWorkspace()
        let file = FileScreenViewModel(
            scope: FilesScope(environmentId: "env-1", threadId: "thr-1", projectId: "p-goat", cwd: "/w/goat"), client: workspace.client,
            path: "README.md", line: nil
        )
        try tap(issueLink, in: workspace) { $0.modifier(FilePreviewLinks(viewModel: file)) }
        XCTAssertEqual(workspace.navigator.path.last, issueRoute(), "file and page previews")

        workspace = try await makeWorkspace()
        let target = GoatPullRequestTarget(environmentId: "env-1", projectId: "p-goat", repository: "goat-si/goat", number: 3, host: "github.com")
        try tap(issueLink, in: workspace) { $0.opensForgeLinks(from: target, coordinator: PullRequestCoordinatorStore(client: workspace.client)) }
        XCTAssertEqual(workspace.navigator.path.last, issueRoute(), "pull request")

        workspace = try await makeWorkspace()
        workspace.navigator.navigate(.projectFiles(environmentId: "env-1", projectId: "p-goat"))
        try tap(issueLink, in: workspace) { $0.opensLinksInApp() }
        XCTAssertEqual(workspace.navigator.path.last, issueRoute(), "the page on top says where the link came from")
    }

    func testAnIssueLinkInABotChatOpensTheIssuePage() async throws {
        let workspace = try await makeWorkspace()
        let state = GoatBotRouteState()
        var external: [URL] = []
        let navigation = GoatBotRouteScreen.navigation(workspace: workspace, state: state, botMachineID: { "env-1" }, openURL: { external.append($0) })
        XCTAssertTrue(navigation.openForgeLink(try url(issueLink)))
        XCTAssertEqual(workspace.navigator.path.last, issueRoute())
        XCTAssertNil(state.issue)

        state.isHomePresented = true
        XCTAssertTrue(navigation.openForgeLink(try url(issueLink)))
        XCTAssertFalse(state.isHomePresented, "Home closes before the page opens")
        XCTAssertTrue(navigation.openForgeLink(try url("goat2://threads/env-1/thr-9")))
        XCTAssertEqual(workspace.navigator.path.last?.name, .thread)
        XCTAssertTrue(navigation.openForgeLink(try url("https://example.com/x")))
        XCTAssertEqual(external, [try url("https://example.com/x")])
        XCTAssertFalse(navigation.openForgeLink(try url("mailto:me@example.com")), "mail stays with the system")
    }

    func testAnIssueWithoutAProjectHereHasNoPage() async throws {
        let workspace = try await makeWorkspace()
        let issue = ForgeIssueRef(host: "github.com", repository: "goat-si/goat", number: 9)
        let projects = [ForgeIssueProjectOption(environmentId: "env-1", projectId: "p-goat", title: "goat", workspaceRoot: "/w/goat", repository: "goat-si/goat")]
        XCTAssertFalse(workspace.navigator.openIssue(issue, environmentID: "env-1", workspaceRoot: "/w/other", projects: projects))
        XCTAssertFalse(workspace.navigator.openIssue(issue, environmentID: "env-2", workspaceRoot: "/w/goat", projects: projects))
        XCTAssertTrue(workspace.navigator.openIssue(
            issue, environmentID: "env-1", projectID: "p-goat", workspaceRoot: "/w/goat-worktree", threadID: "thr-1", url: try url(issueLink), projects: projects
        ), "a terminal in a worktree has another folder")
        XCTAssertEqual(workspace.navigator.path.last, issueRoute(thread: "thr-1"))
        XCTAssertEqual(workspace.webLinkContext, InAppWebLinkContext(environmentID: "env-1", projectID: "p-goat", threadID: "thr-1"))
    }

    func testAMentionOfAComputerThisPhoneKnowsOpensThere() {
        func thread(_ id: String, _ machine: String) -> ThreadSummary {
            ThreadSummary(id: id, title: "T", projectName: "", machineName: machine, previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: machine)
        }
        func machine(_ id: String) -> MachineSummary {
            MachineSummary(id: id, name: id, transportLabel: "", status: .online, activeThreadCount: 0, routeKind: .directLAN, hostAddress: "")
        }
        func resolve(_ threads: [ThreadSummary]) -> WorkspaceViewModel.LinkedThreadResolution {
            WorkspaceViewModel.resolveLinkedThread(
                threadID: "goat2-remote:env-2:thr", currentEnvironmentID: "env-1", threads: threads, machines: [machine("env-1"), machine("env-2")]
            )
        }
        XCTAssertEqual(resolve([thread("env-2::thr", "env-2")]), .resolved(GoatThreadRef(environmentId: "env-2", threadId: "env-2::thr")))
        XCTAssertEqual(resolve([]), .resolved(GoatThreadRef(environmentId: "env-1", threadId: "goat2-remote:env-2:thr")))
    }

    func testTheRemainingScreensUseTheSharedOpener() throws {
        XCTAssertTrue(try Support.source("Features/Artifacts/ArtifactViewerView.swift").components(separatedBy: ".opensLinksInApp(").count == 3)
        XCTAssertTrue(try Support.source("Features/DevTools/Terminal/TerminalView.swift").contains("navigator?.openIssue("))
        XCTAssertTrue(try Support.source("Navigation/WorkspaceRouteRegistrations.swift").contains("openWebLink?(url, nil)"))
    }
}
