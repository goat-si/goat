import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 26, owner request: pull request and issue links in a thread open in the app.
@MainActor
final class Build26ThreadForgeLinkTests: XCTestCase {
    private func project(_ id: String, _ repository: String?, host: String = "github.com", env: String = "env") -> ForgeIssueProjectOption {
        ForgeIssueProjectOption(environmentId: env, projectId: id, title: id, workspaceRoot: "/w/\(id)", host: host, repository: repository)
    }

    private func routing(_ projects: [ForgeIssueProjectOption], threadProject: String? = "p1", root: String? = "/w/p1") -> ThreadForgeLinkRouting {
        ThreadForgeLinkRouting(environmentID: "env", threadID: "thr", threadProjectID: threadProject, workspaceRoot: root, projects: projects)
    }

    private func url(_ value: String) throws -> URL { try XCTUnwrap(URL(string: value)) }

    func testAPullRequestLinkOpensInTheProjectOfItsRepository() throws {
        let routing = routing([project("p1", "goat-si/web"), project("p2", "goat-si/goat"), project("p3", "goat-si/goat", env: "other")])
        let pull = "https://github.com/goat-si/goat/pull/7086#discussion_r1"
        XCTAssertEqual(routing.destination(for: try url(pull)), .changeRequest(projectID: "p2", url: pull))
        let sibling = "https://github.com/someone/else/pull/3"
        XCTAssertEqual(routing.destination(for: try url(sibling)), .changeRequest(projectID: "p1", url: sibling), "a project on the host lends its sign-in")
        let merge = "https://gitlab.com/group/sub/repo/-/merge_requests/12"
        XCTAssertNil(routing.destination(for: try url(merge)), "no project on that host")
        let onGitLab = self.routing([project("p1", "group/sub/repo", host: "gitlab.com")])
        XCTAssertEqual(onGitLab.destination(for: try url(merge)), .changeRequest(projectID: "p1", url: merge))
    }

    func testAnIssueLinkOpensOnlyWhereTheHostCanReadIt() throws {
        let routing = routing([project("p1", "goat-si/web"), project("p2", "goat-si/goat")])
        guard case .issue(let target)? = routing.destination(for: try url("https://github.com/goat-si/goat/issues/42#issuecomment-9")) else {
            return XCTFail("an issue link opens the issue")
        }
        XCTAssertEqual(target.issue, ForgeIssueRef(host: "github.com", repository: "goat-si/goat", number: 42))
        XCTAssertEqual(target.workspaceRoot, "/w/p2")
        XCTAssertEqual(target.threadID, "thr")
        let gitLab = self.routing([project("p1", "g/r", host: "gitlab.com")])
        for link in ["https://gitlab.com/g/r/-/issues/4", "https://gitlab.com/g/r/issues/4"] {
            XCTAssertNil(gitLab.destination(for: try url(link)), link)
        }
    }

    func testEveryOtherLinkStaysInTheBrowser() throws {
        let routing = routing([project("p1", "goat-si/goat")])
        for link in [
            "https://github.com/goat-si/goat", "https://github.com/goat-si/goat/issues", "https://github.com/goat-si/goat/issues/new",
            "https://github.com/goat-si/goat/issues/0", "https://github.com/goat-si/goat/pull/x", "https://example.com/a/b/pull/3",
            "https://user:pw@github.com/goat-si/goat/pull/3", "http://github.com/goat-si/goat/issues/3", "mailto:a@b.c",
        ] {
            XCTAssertNil(routing.destination(for: try url(link)), link)
        }
    }

    /// A machine behind a hub lists no projects on the phone, and its threads still name their project.
    func testAThreadBehindAHubUsesItsOwnProject() throws {
        let pull = "https://github.com/goat-si/goat/pull/1"
        XCTAssertEqual(routing([]).destination(for: try url(pull)), .changeRequest(projectID: "p1", url: pull))
        XCTAssertNil(routing([], threadProject: nil).destination(for: try url(pull)))
        XCTAssertNil(routing([], root: nil).destination(for: try url("https://github.com/goat-si/goat/issues/1")))
        XCTAssertEqual(routing([project("p1", nil)]).destination(for: try url(pull)), .changeRequest(projectID: "p1", url: pull))
    }

    func testThePreferenceIsOnUntilTurnedOff() {
        let storage = MemoryPreferenceStorage()
        XCTAssertTrue(ThreadForgeLinkPreference.opensInApp(storage))
        storage.saveData(Data(#"{"pullRequestLinksOpenInApp":false}"#.utf8))
        XCTAssertFalse(ThreadForgeLinkPreference.opensInApp(storage))
        storage.saveData(Data(#"{"pullRequestLinksOpenInApp":true}"#.utf8))
        XCTAssertTrue(ThreadForgeLinkPreference.opensInApp(storage))
    }

    func testATapGoesToThePullRequestScreenAndTheBrowserOnlyWhenItMust() throws {
        let viewModel = ThreadDetailViewModel(threadID: "thr", machineID: "env", client: PreviewGoatCoreClient())
        var opened: [String] = [], external: [URL] = []
        var destinations = ThreadChromeDestinations.none
        destinations.openChangeRequestWithFallback = { raw, project, _ in opened.append("\(project ?? "-") \(raw)"); return true }
        func tap(_ link: String, inApp: Bool = true) throws -> Bool {
            ThreadForgeLinksModifier.open(
                try url(link), viewModel: viewModel, destinations: destinations, projectID: "p1", opensInApp: inApp,
                openExternal: { external.append($0) }, showIssue: { _ in }
            )
        }
        XCTAssertTrue(try tap("https://github.com/goat-si/goat/pull/7086"))
        XCTAssertEqual(opened, ["p1 https://github.com/goat-si/goat/pull/7086"])
        XCTAssertFalse(try tap("https://github.com/goat-si/goat/pull/7086", inApp: false))
        XCTAssertFalse(try tap("https://example.com/page"))
        XCTAssertEqual(opened.count, 1)
        XCTAssertTrue(external.isEmpty)
    }

    /// Every place that draws markdown links asks for the app first. The system opens only what nobody took.
    func testMarkdownLinksAskTheAppFirst() throws {
        let pull = try url("https://github.com/goat-si/goat/pull/7086"), page = try url("https://example.com")
        var asked: [URL] = []
        let take: (URL) -> Bool = { asked.append($0); return $0 == pull }
        XCTAssertEqual(ThreadInlineMarkdownRenderer.resolveOpenURL(pull, handler: nil, openForgeLink: take), .handledForgeLink)
        XCTAssertEqual(ThreadInlineMarkdownRenderer.resolveOpenURL(page, handler: nil, openForgeLink: take), .fallbackToSystemURL(page))
        XCTAssertEqual(asked, [pull, page])
        XCTAssertEqual(ThreadInlineMarkdownRenderer.resolveOpenURL(pull, handler: nil), .fallbackToSystemURL(pull))
    }
}
