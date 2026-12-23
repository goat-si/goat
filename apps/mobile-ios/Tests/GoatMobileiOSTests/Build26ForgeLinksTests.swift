import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 26 lane I2: pull request and issue links open in the app.
@MainActor
final class Build26ForgeLinksTests: XCTestCase {
    private func parsed(_ url: String) -> String? {
        guard case .pullRequest(_, _, let repository, let number, let host, _, _)? = PullRequestLinkParser.route(
            fromURL: url, environmentId: "e", projectId: "p"
        ) else { return nil }
        return "\(host ?? "") \(repository) \(number)"
    }

    // MARK: - I-26: every forge the host knows

    func testPullRequestLinksOfEveryForge() {
        XCTAssertEqual(parsed("https://bitbucket.org/team/app/pull-requests/12/fix-login/diff"), "bitbucket.org team/app 12")
        XCTAssertEqual(parsed("https://github.com/goat-si/goat/pull/7/files#diff-ab"), "github.com goat-si/goat 7")
        XCTAssertEqual(parsed("https://codeberg.org/a/b/pulls/3"), "codeberg.org a/b 3")
        XCTAssertEqual(parsed("https://git.corp.example:8443/group/sub/app/-/merge_requests/9/diffs"), "git.corp.example:8443 group/sub/app 9")
        XCTAssertNil(parsed("https://github.com/goat-si/goat/blob/main/pull/7"), "a file path is no pull request")
        XCTAssertNil(parsed("https://github.com/goat-si/goat/issues/7"))
        XCTAssertNil(parsed("https://github.com/goat-si/goat/pull/0"))
        XCTAssertNil(parsed("ftp://github.com/goat-si/goat/pull/7"))
    }

    // MARK: - I-24: the part of the pull request a link names

    func testTheLinkPicksTheTab() {
        let pr = "https://github.com/goat-si/goat/pull/7"
        let expected: [(String, PullRequestDetailTab)] = [
            (pr, .overview), ("\(pr)/files", .overview), ("\(pr)/checks", .overview), ("\(pr)#diff-0a1b", .overview),
            ("\(pr)/commits", .activity), ("\(pr)#issuecomment-55", .activity), ("\(pr)#discussion_r66", .activity),
            ("\(pr)/files#r66", .activity), ("\(pr)#pullrequestreview-77", .activity),
            ("https://gitlab.com/g/a/-/merge_requests/7#note_88", .activity), ("\(pr)#timeline", .activity), ("\(pr)#commits", .activity),
        ]
        for (url, tab) in expected { XCTAssertEqual(PullRequestDetailTab.initialTab(for: url), tab, url) }
        XCTAssertEqual(PullRequestDetailTab.initialTab(for: nil), .overview)
    }

    func testAnchorsNameTheirRow() {
        let base = "https://github.com/goat-si/goat/pull/7"
        XCTAssertEqual(PullRequestLinkAnchor("\(base)/files#discussion-diff-66R5-L9"), .timeline("discussion_r66"))
        XCTAssertEqual(PullRequestLinkAnchor("\(base)#%64iscussion_r66"), .timeline("discussion_r66"))
        XCTAssertEqual(PullRequestLinkAnchor("\(base)/commits/\(String(repeating: "a", count: 40))"), .files)
        XCTAssertNil(PullRequestLinkAnchor(base))
        XCTAssertNil(PullRequestLinkAnchor("https://github.com/goat-si/goat/issues/7#issuecomment-1"))
        for digest in ["bcea8deb9d67b305e28c4a0b0d021615", "066802cf2cf056706e4e4951cb7dff2717a2ae32fd9797c1f1b41062d57db929"] {
            XCTAssertTrue(PullRequestLinkAnchor.digest(digest, names: "src/hello world.ts"))
            XCTAssertFalse(PullRequestLinkAnchor.digest(digest, names: "other.ts"))
        }

        let activity = PullRequestActivityRecord(
            comments: [PullRequestActivityComment(id: "C1", body: "x", url: "\(base)#issuecomment-55")],
            discussions: [PullRequestActivityThread(
                id: "D1", thread: ReviewThread(id: "D1", path: "a.swift", line: 1, side: .right, isResolved: true, isOutdated: false, comments: [], commentCount: 0),
                linkURLs: ["\(base)#discussion_r66", "\(base)#pullrequestreview-77"]
            )]
        )
        XCTAssertEqual(activity.rowID(named: "issuecomment-55"), "comment:C1")
        XCTAssertEqual(activity.rowID(named: "discussion_r66"), "discussion:D1")
        XCTAssertEqual(activity.rowID(named: "pullrequestreview-77"), "discussion:D1", "a review without text shows through its comments")
        XCTAssertNil(activity.rowID(named: "issuecomment-1"))
    }

    private func target(_ url: String? = nil) -> GoatPullRequestTarget {
        GoatPullRequestTarget(
            environmentId: "e", projectId: "p-goat", repository: "goat-si/goat", number: 7, host: "github.com", navigationUrl: url
        )
    }

    func testALinkedCommentShowsWithoutChangingTheSavedFilter() {
        let hidden = PullRequestActivityVisibility(bots: false, resolved: false)
        let coordinator = PullRequestCoordinatorStore(client: PreviewGoatCoreClient())
        let saved = coordinator.preferences.activityVisibility
        defer { coordinator.preferences.setActivityVisibility(saved) }
        coordinator.preferences.setActivityVisibility(hidden)
        let url = "https://github.com/goat-si/goat/pull/7#issuecomment-55"
        let activity = PullRequestActivityRecord(comments: [
            PullRequestActivityComment(id: "C1", author: PullRequestActor(login: "ci", isBot: true), body: "x", url: url),
        ])
        let detail = PullRequestDetailRecord(
            entry: PullRequestListEntry(
                environmentId: "e", environmentLabel: "E", projectId: "p-goat", repository: "goat-si/goat", number: 7, host: "github.com",
                title: "T", url: "https://github.com/goat-si/goat/pull/7", state: .open, headBranch: "f", baseBranch: "main", headSha: "a"
            ),
            body: ""
        )
        let linked = PullRequestDetailViewModel(target: target(url), coordinator: coordinator, detail: detail, activity: activity)
        XCTAssertEqual(linked.selectedTab, .activity)
        XCTAssertEqual(linked.filteredActivity.rows.map(\.id), ["comment:C1"])
        linked.resolveLink()
        XCTAssertEqual(linked.link.scrollID, "comment:C1")
        XCTAssertEqual(coordinator.preferences.activityVisibility, hidden)
        linked.link.scrollID = nil
        linked.resolveLink()
        XCTAssertNil(linked.link.scrollID, "a refresh does not pull the page back to the comment")
        let plain = PullRequestDetailViewModel(target: target(), coordinator: coordinator, detail: detail, activity: activity)
        XCTAssertTrue(plain.filteredActivity.rows.isEmpty)
    }

    // MARK: - I-05 and I-06: links open in the app

    private let projects = [
        ForgeIssueProjectOption(environmentId: "e", projectId: "p-goat", title: "goat", workspaceRoot: "/w/goat", repository: "goat-si/goat"),
        ForgeIssueProjectOption(environmentId: "e", projectId: "p-pen", title: "pen", workspaceRoot: "/w/pen", repository: "goat-si/pen"),
        ForgeIssueProjectOption(environmentId: "other", projectId: "p-far", title: "far", workspaceRoot: "/w/far", repository: "goat-si/far"),
    ]
    private var context: ForgeLinkContext {
        ForgeLinkContext(environmentID: "e", projectID: "p-goat", host: "github.com", projects: projects)
    }

    private func project(_ url: String) -> String? {
        guard case .pullRequest(.pullRequest(_, let project, _, _, _, _, _))? = context.destination(for: URL(string: url)!) else { return nil }
        return project
    }

    func testLinksOpenForTheirOwnProject() {
        XCTAssertEqual(project("https://github.com/goat-si/pen/pull/3"), "p-pen")
        XCTAssertEqual(project("https://github.com/Goat-SI/Goat/pull/3#discussion_r1"), "p-goat")
        XCTAssertEqual(project("https://github.com/apple/swift/pull/3"), "p-goat", "borrows this project on the same forge")
        XCTAssertNil(project("https://gitlab.com/a/b/-/merge_requests/3"), "another forge opens in the browser")
        XCTAssertNil(context.destination(for: URL(string: "https://example.com/docs")!))
        XCTAssertEqual(
            context.destination(for: URL(string: "https://github.com/goat-si/pen/issues/4")!),
            .issue(ForgeIssueLink(environmentID: "e", cwd: "/w/pen", ref: ForgeIssueRef(host: "github.com", repository: "goat-si/pen", number: 4)))
        )
    }

    /// Pull requests on a peer load through a thread on that machine.
    func testALinkInTheSameProjectKeepsTheThread() {
        let context = ForgeLinkContext(environmentID: "e", projectID: "p-goat", host: "github.com", threadID: "thr-1", projects: projects)
        func thread(_ url: String) -> String? {
            guard case .pullRequest(.pullRequest(_, _, _, _, _, let thread, _))? = context.destination(for: URL(string: url)!) else { return nil }
            return thread
        }
        XCTAssertEqual(thread("https://github.com/goat-si/goat/pull/3"), "thr-1")
        XCTAssertNil(thread("https://github.com/goat-si/pen/pull/3"), "the thread belongs to another project")
    }

    private struct LinkProbe: View {
        @Environment(\.openURL) private var openURL
        let capture: (OpenURLAction) -> Void
        var body: some View {
            capture(openURL)
            return Color.black.frame(width: 4, height: 4)
        }
    }

    func testTextInsideTheScreenHandsItsLinksToTheHandler() throws {
        var action: OpenURLAction?
        var opened: [String] = []
        let view = LinkProbe { action = $0 }.interceptsLinks { url in
            opened.append(url.absoluteString)
            return true
        }
        XCTAssertNotNil(ImageRenderer(content: view).cgImage)
        try XCTUnwrap(action)(URL(string: "https://github.com/goat-si/goat/pull/3")!)
        XCTAssertEqual(opened, ["https://github.com/goat-si/goat/pull/3"])
    }
}
