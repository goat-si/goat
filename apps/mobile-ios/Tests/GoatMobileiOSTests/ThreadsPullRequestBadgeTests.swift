import XCTest
@testable import GoatMobileiOSCore

/// P6G4-12: a thread with linked pull requests shows RN's badge, and a tap opens the pull request or the thread's
/// pull request list (`thread-pr-presentation.ts:64-136`, `threadPullRequests.ts:290-308`,
/// `use-open-thread-pull-requests.ts:13-38`).
final class ThreadsPullRequestBadgeTests: XCTestCase {
    private func link(_ number: Int, state: PrState? = .open, draft: Bool = false, depth: Int = 0,
                      source: String = "manual", updated: UInt64 = 0) -> ThreadLinkedPullRequestRecord {
        ThreadLinkedPullRequestRecord(environmentId: "mac-studio", projectId: "p-goat", repository: "goat-si/goat",
                                      number: number, host: "github.com",
                                      url: "https://github.com/goat-si/goat/pull/\(number)", state: state,
                                      isDraft: draft, updatedAtMs: updated, depth: depth, source: source)
    }

    private func thread(_ links: [ThreadLinkedPullRequestRecord]) -> ThreadSummary {
        ThreadSummary(id: "t1", title: "T", projectName: "", machineName: "", previewText: "", runState: .idle,
                      unreadCount: 0, isPinned: false, machineID: "mac-studio")
    }

    func testNoVisibleLinkShowsNoBadge() {
        XCTAssertNil(ThreadPullRequestBadge.resolve([]))
        XCTAssertNil(ThreadPullRequestBadge.resolve([link(1, source: "stack-dismissed")]))
    }

    func testOneLinkOpensThePullRequest() throws {
        let badge = try XCTUnwrap(ThreadPullRequestBadge.resolve([link(12)]))
        XCTAssertEqual(badge.label, "12")
        XCTAssertEqual(badge.accessibilityLabel, "#12 pull request open")
        XCTAssertEqual(badge.actionAccessibilityLabel, "Open #12 pull request open")
        XCTAssertEqual(badge.route(for: thread([link(12)])),
                       .pullRequest(environmentId: "mac-studio", projectId: "p-goat", repository: "goat-si/goat",
                                    number: 12, host: "github.com", threadId: "t1",
                                    navigationUrl: "https://github.com/goat-si/goat/pull/12"))
        XCTAssertEqual(ThreadPullRequestBadge.resolve([link(7, draft: true)])?.accessibilityLabel, "#7 pull request draft")
        XCTAssertEqual(ThreadPullRequestBadge.resolve([link(8, state: nil)])?.accessibilityLabel,
                       "#8 pull request status pending")
    }

    func testSeparateLinksListWithACount() throws {
        let links = [link(3, updated: 1), link(4, state: .merged, updated: 2)]
        let badge = try XCTUnwrap(ThreadPullRequestBadge.resolve(links))
        XCTAssertEqual(badge.label, "+2")
        XCTAssertEqual(badge.accessibilityLabel, "2 linked pull requests, overall open")
        XCTAssertEqual(badge.actionAccessibilityLabel, "Show 2 linked pull requests, overall open")
        XCTAssertEqual(badge.route(for: thread(links)),
                       .threadPullRequests(GoatThreadRef(environmentId: "mac-studio", threadId: "t1")))
    }

    func testAStackShowsItsLayers() throws {
        let links = [link(1, depth: 0), link(2, depth: 1), link(3, state: .merged, depth: 2)]
        let badge = try XCTUnwrap(ThreadPullRequestBadge.resolve(links))
        XCTAssertEqual(badge.label, "3")
        XCTAssertEqual(badge.kind, .stack(layers: 3))
        XCTAssertEqual(badge.accessibilityLabel, "3 pull requests in stack, open")
        XCTAssertEqual(badge.number, 2, "the open top layer leads")
    }

    func testTheOverallStateFollowsRN() {
        XCTAssertEqual(ThreadPullRequestBadge.resolve([link(1, state: .merged), link(2, state: .merged)])?.state, .merged)
        XCTAssertEqual(ThreadPullRequestBadge.resolve([link(1, state: .merged), link(2, state: .closed)])?.state, .closed)
        let drafts = ThreadPullRequestBadge.resolve([link(1, draft: true), link(2, draft: true)])
        XCTAssertEqual(drafts?.state, .open)
        XCTAssertEqual(drafts?.isDraft, true)
    }

    /// A control whose RN screen is not registered stays hidden (coordinator rule, navigator `canOpen`).
    func testTheBadgeHidesUntilItsScreenIsRegistered() {
        let row = thread([])
        XCTAssertNil(ThreadRowPullRequest.resolve(for: row, links: [link(12)], canOpen: { _ in false }))
        XCTAssertEqual(ThreadRowPullRequest.resolve(for: row, links: [link(12)], canOpen: { $0 == .pullRequest })?.route.name,
                       .pullRequest)
        XCTAssertNil(ThreadRowPullRequest.resolve(for: row, links: [link(1), link(2)], canOpen: { $0 == .pullRequest }),
                     "several links open ThreadPullRequests")
    }
}
