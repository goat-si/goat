import Foundation

// MARK: - Preview services (fixture data for previews, snapshots and tests)

public actor PreviewPRInlineReviewService: PRInlineReviewService {
    public private(set) var context: PRInlineReviewContext
    public private(set) var submissions: [PRReviewSubmission] = []
    public private(set) var loadCount = 0
    public var forcedError: GoatCoreError?

    public init(context: PRInlineReviewContext = PreviewPRInlineReviewService.sampleContext) {
        self.context = context
    }

    public func setForcedError(_ error: GoatCoreError?) { forcedError = error }
    public func setContext(_ context: PRInlineReviewContext) { self.context = context }

    public func loadReviewContext(prID: String) async throws -> PRInlineReviewContext {
        loadCount += 1
        if let forcedError { throw forcedError }
        return context
    }

    public func submitReview(prID: String, submission: PRReviewSubmission) async throws {
        if let forcedError { throw forcedError }
        submissions.append(submission)
    }

    public func replyToThread(prID: String, threadID: String, body: String) async throws -> ReviewThreadComment {
        if let forcedError { throw forcedError }
        let comment = ReviewThreadComment(id: "reply-\(UUID().uuidString)", authorLogin: "you", body: body, createdAtMs: 1_766_100_000_000)
        if let index = context.threads.firstIndex(where: { $0.id == threadID }) {
            context.threads[index].comments.append(comment)
        }
        return comment
    }

    public func setThreadResolved(prID: String, threadID: String, resolved: Bool) async throws -> ReviewThread {
        if let forcedError { throw forcedError }
        guard let index = context.threads.firstIndex(where: { $0.id == threadID }) else {
            throw GoatCoreError.rpcFailure(message: "This discussion is no longer available.")
        }
        context.threads[index].isResolved = resolved
        return context.threads[index]
    }

    public static let sampleHeadSHA = "4f1c2a9e7b3d5c6f8a0b1c2d3e4f5a6b7c8d9e0f"

    public static var sampleContext: PRInlineReviewContext {
        let path = "apps/mobile-ios/Sources/Features/Inbox/InboxViewModel.swift"
        let hunk = DiffHunkItem(
            header: "@@ -42,7 +42,9 @@ public final class InboxViewModel",
            heading: "public final class InboxViewModel",
            oldStart: 42,
            oldCount: 7,
            newStart: 42,
            newCount: 9,
            lines: [
                DiffLineItem(kind: .context, oldLine: 42, newLine: 42, content: "    public func approve(itemID: String) async -> Bool {"),
                DiffLineItem(kind: .deletion, oldLine: 43, newLine: nil, content: "        guard !isBusy else { return false }"),
                DiffLineItem(kind: .addition, oldLine: nil, newLine: 43, content: "        guard busyItemIDs.insert(itemID).inserted else {"),
                DiffLineItem(kind: .addition, oldLine: nil, newLine: 44, content: "            return false"),
                DiffLineItem(kind: .addition, oldLine: nil, newLine: 45, content: "        }"),
                DiffLineItem(kind: .context, oldLine: 44, newLine: 46, content: "        defer { busyItemIDs.remove(itemID) }"),
                DiffLineItem(kind: .context, oldLine: 45, newLine: 47, content: "        return await resolve(itemID)"),
            ]
        )
        let file = DiffFileDetail(
            summary: DiffFileSummaryItem(path: path, status: .modified, additions: 3, deletions: 1, syntaxHint: "swift"),
            hunks: [hunk]
        )
        let second = DiffFileDetail(
            summary: DiffFileSummaryItem(path: "apps/mobile-ios/README.md", status: .modified, additions: 1, deletions: 0, syntaxHint: "markdown"),
            hunks: [
                DiffHunkItem(
                    header: "@@ -12,2 +12,3 @@",
                    oldStart: 12,
                    oldCount: 2,
                    newStart: 12,
                    newCount: 3,
                    lines: [
                        DiffLineItem(kind: .context, oldLine: 12, newLine: 12, content: "## Inbox"),
                        DiffLineItem(kind: .addition, oldLine: nil, newLine: 13, content: "Approvals hold one in-flight request per item."),
                        DiffLineItem(kind: .context, oldLine: 13, newLine: 14, content: ""),
                    ]
                ),
            ]
        )
        return PRInlineReviewContext(
            prID: "pr-6472",
            number: 6472,
            repository: "goat-si/goat",
            title: "Native iOS design tokens",
            headSHA: sampleHeadSHA,
            files: [file, second],
            threads: [
                ReviewThread(
                    id: "thread-1",
                    path: path,
                    line: 43,
                    side: .right,
                    comments: [
                        ReviewThreadComment(
                            id: "c-1",
                            authorLogin: "mina",
                            body: "Should a second tap on another item wait here?",
                            createdAtMs: 1_766_000_000_000
                        ),
                    ]
                ),
            ],
            permissions: PRReviewPermissions()
        )
    }
}

public actor PreviewDecisionHistoryService: DecisionHistoryService {
    public var targets: DecisionHistoryTargets
    public var pagesByEnvironment: [String: DecisionHistoryPage]
    public var failingEnvironmentIDs: Set<String> = []
    public private(set) var requests: [(environmentID: String, includeClosed: Bool, limit: Int)] = []

    public init(
        targets: DecisionHistoryTargets = PreviewDecisionHistoryService.sampleTargets,
        pagesByEnvironment: [String: DecisionHistoryPage] = PreviewDecisionHistoryService.samplePages
    ) {
        self.targets = targets
        self.pagesByEnvironment = pagesByEnvironment
    }

    public func setFailing(_ environmentIDs: Set<String>) { failingEnvironmentIDs = environmentIDs }
    public func setPage(_ page: DecisionHistoryPage, for environmentID: String) { pagesByEnvironment[environmentID] = page }
    public func requestCount() -> Int { requests.count }
    public func lastRequest() -> (environmentID: String, includeClosed: Bool, limit: Int)? { requests.last }

    public func loadTargets() async -> DecisionHistoryTargets { targets }

    public func loadDecisions(environmentID: String, includeClosed: Bool, limit: Int) async throws -> DecisionHistoryPage {
        requests.append((environmentID, includeClosed, limit))
        if failingEnvironmentIDs.contains(environmentID) {
            throw GoatCoreError.environmentOffline(environmentID: environmentID)
        }
        let page = pagesByEnvironment[environmentID] ?? DecisionHistoryPage(items: [])
        let items = includeClosed ? page.items : page.items.filter { $0.status == .open }
        return DecisionHistoryPage(items: Array(items.prefix(limit)), truncated: page.truncated, unavailableHosts: page.unavailableHosts)
    }

    public static let sampleTargets = DecisionHistoryTargets(
        hasPairedMachines: true,
        environments: [DecisionHistoryEnvironment(id: "env-studio", label: "mac-studio")]
    )

    public static var samplePages: [String: DecisionHistoryPage] {
        [
            "env-studio": DecisionHistoryPage(
                items: [
                    DecisionHistoryItem(
                        id: "dec-store",
                        host: "mac-studio",
                        title: "Pick the outbox store",
                        context: "The outbox needs a durable store before offline send ships.",
                        status: .open,
                        requiredProfile: "owner",
                        humanRequired: true,
                        options: [
                            DecisionHistoryOption(id: "sqlite", label: "SQLite", consequence: "One file, WAL mode"),
                            DecisionHistoryOption(id: "files", label: "Plain files", consequence: "No migrations"),
                        ],
                        recommendedOptionID: "sqlite",
                        expiresAt: Date(timeIntervalSince1970: 1_766_200_000)
                    ),
                    DecisionHistoryItem(
                        id: "dec-merge",
                        host: "mac-studio",
                        title: "Merge method for the release branch",
                        context: "Release notes are generated from merge commits.",
                        status: .answered,
                        requiredProfile: "maintainer",
                        options: [
                            DecisionHistoryOption(id: "squash", label: "Squash"),
                            DecisionHistoryOption(id: "merge", label: "Merge commit"),
                        ],
                        recommendedOptionID: "squash",
                        answer: "squash",
                        answeredBy: "jun",
                        answeredByLabel: "Jun"
                    ),
                    DecisionHistoryItem(
                        id: "dec-retry",
                        title: "Retry the flaky upload?",
                        context: "The TestFlight upload timed out twice.",
                        status: .expired,
                        requiredProfile: "read-only"
                    ),
                ]
            ),
        ]
    }
}
