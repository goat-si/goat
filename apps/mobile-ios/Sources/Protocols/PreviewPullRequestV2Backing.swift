import Foundation

final class PreviewPullRequestV2Backing {
    var entries: [PullRequestListEntry]
    var detailsByKey: [String: PullRequestDetailRecord]
    var activitiesByKey: [String: PullRequestActivityRecord]
    var diffsByKey: [String: [PullRequestDiffPage]]
    var withheldByKey: [String: [String: DiffFileDetail]]
    var viewedByKey: [String: Set<String>]
    var stacksByKey: [String: PullRequestStackRecord]
    var guidesByKey: [String: PullRequestReviewGuideEnvelope]
    var linkedThreadsByKey: [String: [PullRequestLinkedThread]]
    var labelCatalog: [PullRequestLabelItem]
    var reviewerCatalog: [PullRequestReviewerEntry]
    var threadLinksByThread: [String: [ThreadLinkedPullRequestRecord]]
    var nextIDCounter: Int = 100

    init() {
        let nowMs: UInt64 = 1_766_100_000_000
        let labels = [
            PullRequestLabelItem(name: "ios", color: "0E8A16", description: "Native iOS application", isApplied: true),
            PullRequestLabelItem(name: "parity", color: "5319E7", description: "RN to native 1:1 parity", isApplied: true),
            PullRequestLabelItem(name: "bug", color: "D73A4A", description: "Something isn't working", isApplied: false),
            PullRequestLabelItem(name: "design", color: "FBCA04", description: "Visual polish & tokens", isApplied: false),
            PullRequestLabelItem(name: "docs", color: "1D76DB", description: "Documentation updates", isApplied: false),
        ]
        self.labelCatalog = labels

        let reviewers = [
            PullRequestReviewerEntry(id: "rev-mina", login: "mina", name: "Mina Park", reviewState: "APPROVED", isRequested: true),
            PullRequestReviewerEntry(id: "rev-jun", login: "jun", name: "Jun Lee", reviewState: nil, isRequested: true),
            PullRequestReviewerEntry(id: "rev-alex", login: "alex", name: "Alex Chen", reviewState: nil, isRequested: false),
            PullRequestReviewerEntry(id: "team-mobile", login: "mobile-core", name: "Mobile Core", isTeam: true, isRequested: false),
        ]
        self.reviewerCatalog = reviewers

        let pr6528 = PullRequestListEntry(
            environmentId: "mac-studio",
            environmentLabel: "mac-studio",
            projectId: "proj-goat",
            projectName: "goat",
            repository: "goat-si/goat",
            number: 6528,
            providerName: "GitHub",
            title: "feat(mobile-ios): Pull request routes, inline review and guide",
            url: "https://github.com/goat-si/goat/pull/6528",
            state: .open,
            isDraft: false,
            mergeability: .mergeable,
            author: PullRequestActor(login: "jun", name: "Jun Lee"),
            headBranch: "goat2_nt_ios_s12_pull_requests",
            baseBranch: "goat2_native_ios_trunk",
            headSha: "4f1c2a9e7b3d5c6f8a0b1c2d3e4f5a6b7c8d9e0f",
            labels: [labels[0], labels[1]],
            checksState: .passing,
            reviewDecision: .approved,
            viewerReviewRequested: false,
            viewerIsAuthor: true,
            additions: 412,
            deletions: 89,
            changedFiles: 8,
            stack: PullRequestStackPosition(position: 2, total: 3),
            createdAtMs: nowMs - 86_400_000,
            updatedAtMs: nowMs - 300_000,
            canWrite: true
        )

        let pr6539 = PullRequestListEntry(
            environmentId: "mac-studio",
            environmentLabel: "mac-studio",
            projectId: "proj-goat",
            projectName: "goat",
            repository: "goat-si/goat",
            number: 6539,
            providerName: "GitHub",
            title: "fix(mobile-ios): Align diff word wrap with appearance preferences",
            url: "https://github.com/goat-si/goat/pull/6539",
            state: .open,
            isDraft: false,
            mergeability: .conflicting,
            author: PullRequestActor(login: "mina", name: "Mina Park"),
            headBranch: "fix/diff-word-wrap",
            baseBranch: "goat2_native_ios_trunk",
            headSha: "9c8b7a6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b",
            labels: [labels[0], labels[2]],
            checksState: .failing,
            reviewDecision: .changesRequested,
            viewerReviewRequested: true,
            viewerIsAuthor: false,
            additions: 64,
            deletions: 19,
            changedFiles: 3,
            createdAtMs: nowMs - 172_800_000,
            updatedAtMs: nowMs - 1_800_000,
            canWrite: true
        )

        let pr6540 = PullRequestListEntry(
            environmentId: "cc-linux-01",
            environmentLabel: "cc-linux-01",
            projectId: "proj-pen",
            projectName: "pen",
            repository: "goat-si/pen",
            number: 6540,
            providerName: "GitHub",
            title: "WIP: Stream cursor reconnection backoff on slow cellular links",
            url: "https://github.com/goat-si/pen/pull/6540",
            state: .open,
            isDraft: true,
            mergeability: .mergeable,
            author: PullRequestActor(login: "alex", name: "Alex Chen"),
            headBranch: "feat/cellular-backoff",
            baseBranch: "main",
            headSha: "1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b",
            labels: [labels[3]],
            checksState: .pending,
            reviewDecision: .reviewRequired,
            viewerReviewRequested: true,
            viewerIsAuthor: false,
            additions: 128,
            deletions: 12,
            changedFiles: 4,
            stack: PullRequestStackPosition(position: 2, total: 2),
            createdAtMs: nowMs - 259_200_000,
            updatedAtMs: nowMs - 7_200_000,
            canWrite: true
        )

        let pr6510 = PullRequestListEntry(
            environmentId: "mac-studio",
            environmentLabel: "mac-studio",
            projectId: "proj-goat",
            projectName: "goat",
            repository: "goat-si/goat",
            number: 6510,
            providerName: "GitHub",
            title: "feat(mobile-ios): Artifact viewer sheets and version history",
            url: "https://github.com/goat-si/goat/pull/6510",
            state: .merged,
            isDraft: false,
            mergeability: .unknown,
            author: PullRequestActor(login: "jun", name: "Jun Lee"),
            headBranch: "goat2_wave10f_ios_artifacts",
            baseBranch: "goat2_native_ios_trunk",
            headSha: "7d6e5f4a3b2c1d0e9f8a7b6c5d4e3f2a1b0c9d8e",
            labels: [labels[0]],
            checksState: .passing,
            reviewDecision: .approved,
            viewerReviewRequested: false,
            viewerIsAuthor: true,
            additions: 310,
            deletions: 44,
            changedFiles: 6,
            createdAtMs: nowMs - 432_000_000,
            updatedAtMs: nowMs - 86_400_000,
            canWrite: true
        )

        let pr6499 = PullRequestListEntry(
            environmentId: "mac-studio",
            environmentLabel: "mac-studio",
            projectId: "proj-goat",
            projectName: "goat",
            repository: "goat-si/goat",
            number: 6499,
            providerName: "GitHub",
            title: "experiment: Prototype legacy diff pager",
            url: "https://github.com/goat-si/goat/pull/6499",
            state: .closed,
            isDraft: false,
            mergeability: .unknown,
            author: PullRequestActor(login: "mina", name: "Mina Park"),
            headBranch: "exp/legacy-pager",
            baseBranch: "goat2_native_ios_trunk",
            headSha: "abcdef0123456789abcdef0123456789abcdef01",
            labels: [labels[4]],
            checksState: .cancelled,
            reviewDecision: .none,
            viewerReviewRequested: false,
            viewerIsAuthor: false,
            additions: 45,
            deletions: 90,
            changedFiles: 2,
            createdAtMs: nowMs - 604_800_000,
            updatedAtMs: nowMs - 172_800_000,
            canWrite: true
        )

        self.entries = [pr6528, pr6539, pr6540, pr6510, pr6499]

        let sampleChecks: [PrCheckRunItem] = [
            PrCheckRunItem(checkID: "chk-1", name: "Native iOS build and tests", status: .completed, conclusion: .success, detailsURL: "https://github.com/goat-si/goat/runs/1"),
            PrCheckRunItem(checkID: "chk-2", name: "PR Fast Gate", status: .completed, conclusion: .success, detailsURL: "https://github.com/goat-si/goat/runs/2"),
            PrCheckRunItem(checkID: "chk-3", name: "Discipline checks", status: .completed, conclusion: .success, detailsURL: "https://github.com/goat-si/goat/runs/3"),
        ]
        let failingChecks: [PrCheckRunItem] = [
            PrCheckRunItem(checkID: "chk-f1", name: "iOS Simulator build", status: .completed, conclusion: .failure, detailsURL: "https://github.com/goat-si/goat/runs/10"),
            PrCheckRunItem(checkID: "chk-f2", name: "PR Fast Gate", status: .completed, conclusion: .success, detailsURL: "https://github.com/goat-si/goat/runs/11"),
        ]

        var details: [String: PullRequestDetailRecord] = [:]
        for entry in entries {
            let isFailing = entry.number == 6539
            details[entry.target.storageKey] = PullRequestDetailRecord(
                entry: entry,
                body: "## Summary\n- [x] Register all 13 pull request routes with RN parameters\n- [x] Port filters, saved views, overview, guide, and activity\n- [ ] Verify hosted Xcode 27.2 Simulator build\n\nFollows `PullRequestRouteScreen.tsx` and mounts Wave 12E inline review.",
                checks: isFailing ? failingChecks : sampleChecks,
                checksUrl: "\(entry.url)/checks",
                reviewers: reviewers,
                maintainerCanModify: true,
                autoMergeMethod: nil,
                mergeBlockedReason: isFailing ? "Resolve merge conflicts and failing checks before merging." : nil,
                behindBy: isFailing ? 3 : 0,
                reactions: [
                    PullRequestReactionSummary(content: .thumbsUp, count: 2, viewerHasReacted: true),
                    PullRequestReactionSummary(content: .rocket, count: 1, viewerHasReacted: false),
                ],
                capabilities: PullRequestCapabilities(deleteBranch: entry.state != .open),
                isConnected: true
            )
        }
        self.detailsByKey = details

        let primaryKey = pr6528.target.storageKey
        let sampleContext = PreviewPRInlineReviewService.sampleContext
        let testFile = DiffFileDetail(
            summary: DiffFileSummaryItem(path: "apps/mobile-ios/Tests/GoatMobileiOSTests/PullRequestsTests.swift", status: .added, additions: 42, deletions: 0, syntaxHint: "swift"),
            hunks: [
                DiffHunkItem(
                    header: "@@ -0,0 +1,3 @@",
                    oldStart: 0,
                    oldCount: 0,
                    newStart: 1,
                    newCount: 3,
                    lines: [
                        DiffLineItem(kind: .addition, oldLine: nil, newLine: 1, content: "import XCTest"),
                        DiffLineItem(kind: .addition, oldLine: nil, newLine: 2, content: "final class PullRequestsTests: XCTestCase {}"),
                        DiffLineItem(kind: .addition, oldLine: nil, newLine: 3, content: "// verifies PR route registration"),
                    ]
                ),
            ]
        )
        let extraFile = DiffFileDetail(
            summary: DiffFileSummaryItem(path: "apps/mobile-ios/Sources/Features/PullRequests/PullRequestsDestinations.swift", status: .added, additions: 28, deletions: 0, syntaxHint: "swift"),
            hunks: [
                DiffHunkItem(
                    header: "@@ -0,0 +1,2 @@",
                    oldStart: 0,
                    oldCount: 0,
                    newStart: 1,
                    newCount: 2,
                    lines: [
                        DiffLineItem(kind: .addition, oldLine: nil, newLine: 1, content: "import SwiftUI"),
                        DiffLineItem(kind: .addition, oldLine: nil, newLine: 2, content: "public enum PullRequestsDestinations {}"),
                    ]
                ),
            ]
        )

        var diffs: [String: [PullRequestDiffPage]] = [:]
        var withheld: [String: [String: DiffFileDetail]] = [:]
        for entry in entries {
            diffs[entry.target.storageKey] = [
                PullRequestDiffPage(
                    headSha: entry.headSha,
                    files: sampleContext.files + [testFile],
                    withheldFiles: [
                        PullRequestWithheldFileInfo(path: "apps/mobile-ios/Sources/Features/PullRequests/LargeGeneratedFixture.swift", additions: 620, deletions: 12, revision: entry.headSha),
                    ],
                    nextCursor: "page-2"
                ),
                PullRequestDiffPage(
                    headSha: entry.headSha,
                    files: [extraFile],
                    withheldFiles: [],
                    nextCursor: nil
                ),
            ]
            withheld[entry.target.storageKey] = [
                "apps/mobile-ios/Sources/Features/PullRequests/LargeGeneratedFixture.swift": DiffFileDetail(
                    summary: DiffFileSummaryItem(path: "apps/mobile-ios/Sources/Features/PullRequests/LargeGeneratedFixture.swift", status: .modified, additions: 620, deletions: 12, syntaxHint: "swift"),
                    hunks: [
                        DiffHunkItem(
                            header: "@@ -1,2 +1,3 @@",
                            oldStart: 1,
                            oldCount: 2,
                            newStart: 1,
                            newCount: 3,
                            lines: [
                                DiffLineItem(kind: .context, oldLine: 1, newLine: 1, content: "enum LargeGeneratedFixture {"),
                                DiffLineItem(kind: .addition, oldLine: nil, newLine: 2, content: "    static let version = 2"),
                                DiffLineItem(kind: .context, oldLine: 2, newLine: 3, content: "}"),
                            ]
                        ),
                    ]
                ),
            ]
        }
        self.diffsByKey = diffs
        self.withheldByKey = withheld
        self.viewedByKey = [primaryKey: ["apps/mobile-ios/README.md"]]

        let pr6539Key = pr6539.target.storageKey
        let pr6540Key = pr6540.target.storageKey
        self.stacksByKey = [
            primaryKey: PullRequestStackRecord(
                number: 6524,
                baseBranch: "goat2_native_ios_trunk",
                layers: [
                    PullRequestStackLayer(projectId: "proj-goat", repository: "goat-si/goat", number: 6524, title: "Thread chrome & Git menu", headBranch: "goat2_nt_ios_s6_thread_chrome", headSha: "1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a01", state: .open, position: 1, total: 3, isCurrent: false),
                    PullRequestStackLayer(projectId: "proj-goat", repository: "goat-si/goat", number: 6528, title: pr6528.title, headBranch: pr6528.headBranch, headSha: pr6528.headSha, state: .open, position: 2, total: 3, isCurrent: true),
                    PullRequestStackLayer(projectId: "proj-goat", repository: "goat-si/goat", number: 6539, title: pr6539.title, headBranch: pr6539.headBranch, headSha: pr6539.headSha, state: .open, position: 3, total: 3, isCurrent: false),
                ],
                isFresh: true
            ),
            pr6539Key: PullRequestStackRecord(
                number: 6524,
                baseBranch: "goat2_native_ios_trunk",
                layers: [
                    PullRequestStackLayer(projectId: "proj-goat", repository: "goat-si/goat", number: 6524, title: "Thread chrome & Git menu", headBranch: "goat2_nt_ios_s6_thread_chrome", headSha: "1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a01", state: .open, position: 1, total: 3, isCurrent: false),
                    PullRequestStackLayer(projectId: "proj-goat", repository: "goat-si/goat", number: 6528, title: pr6528.title, headBranch: pr6528.headBranch, headSha: pr6528.headSha, state: .open, position: 2, total: 3, isCurrent: false),
                    PullRequestStackLayer(projectId: "proj-goat", repository: "goat-si/goat", number: 6539, title: pr6539.title, headBranch: pr6539.headBranch, headSha: pr6539.headSha, state: .open, position: 3, total: 3, isCurrent: true),
                ],
                isFresh: true
            ),
            pr6540Key: PullRequestStackRecord(
                number: 6538,
                baseBranch: "main",
                layers: [
                    PullRequestStackLayer(projectId: "proj-pen", repository: "goat-si/pen", number: 6538, title: "feat(pen): Reconnect jitter state machine", headBranch: "feat/pen-reconnect-base", headSha: "8e7d6c5b4a3f2e1d0c9b8a7f6e5d4c3b2a1f0e9d", state: .open, isDraft: false, position: 1, total: 2, isCurrent: false),
                    PullRequestStackLayer(projectId: "proj-pen", repository: "goat-si/pen", number: 6540, title: pr6540.title, headBranch: pr6540.headBranch, headSha: pr6540.headSha, state: .open, isDraft: true, position: 2, total: 2, isCurrent: true),
                ],
                isFresh: true
            ),
        ]

        self.linkedThreadsByKey = [
            primaryKey: [
                PullRequestLinkedThread(id: "thr-keychain", environmentId: "mac-studio", title: "Keychain Cutover Contract"),
                PullRequestLinkedThread(id: "thr-ios-scaffold", environmentId: "mac-studio", title: "M3-A SwiftUI Core Interactive MVP"),
            ],
            pr6540Key: [
                PullRequestLinkedThread(id: "thr-ci-nightly", environmentId: "cc-linux-01", title: "Nightly Simulator Build Regression"),
            ],
        ]

        let sampleActivity = PullRequestActivityRecord(
            comments: [
                PullRequestActivityComment(
                    id: "cmt-1",
                    kind: .reviewSummary,
                    author: PullRequestActor(login: "mina", name: "Mina Park"),
                    body: "Looks solid — verified route detents and filter persistence.",
                    reviewState: "APPROVED",
                    createdAtMs: nowMs - 1_200_000,
                    canEdit: false,
                    reactions: [PullRequestReactionSummary(content: .thumbsUp, count: 1, viewerHasReacted: false)]
                ),
                PullRequestActivityComment(
                    id: "cmt-bot",
                    kind: .issueComment,
                    author: PullRequestActor(login: "github-actions[bot]", name: "GitHub Actions", isBot: true),
                    body: "CI checks passed on commit `4f1c2a9`.",
                    createdAtMs: nowMs - 900_000,
                    canEdit: false
                ),
                PullRequestActivityComment(
                    id: "cmt-2",
                    kind: .issueComment,
                    author: PullRequestActor(login: "jun", name: "Jun Lee"),
                    body: "Ready for final review once Xcode 27.2 passes.",
                    createdAtMs: nowMs - 600_000,
                    canEdit: true,
                    reactions: [PullRequestReactionSummary(content: .eyes, count: 1, viewerHasReacted: true)]
                ),
            ],
            discussions: [
                PullRequestActivityThread(
                    id: "thread-1",
                    thread: sampleContext.threads[0],
                    starter: PullRequestActor(login: "mina", name: "Mina Park"),
                    createdAtMs: nowMs - 1_500_000,
                    nextCommentsCursor: "more-replies-1",
                    commentMetadataByID: [
                        "c-1": PullRequestThreadCommentMeta(canEdit: false, reactions: [PullRequestReactionSummary(content: .thumbsUp, count: 1, viewerHasReacted: false)]),
                    ]
                ),
            ],
            commits: [
                PullRequestActivityCommit(
                    oid: "4f1c2a9e7b3d5c6f",
                    messageHeadline: "feat(mobile-ios): register all 13 pull request routes",
                    author: PullRequestActor(login: "jun", name: "Jun Lee"),
                    committedAtMs: nowMs - 2_400_000
                ),
            ],
            prReactions: [
                PullRequestReactionSummary(content: .thumbsUp, count: 2, viewerHasReacted: true),
            ],
            truncated: false
        )
        var activities: [String: PullRequestActivityRecord] = [:]
        for entry in entries {
            activities[entry.target.storageKey] = sampleActivity
        }
        self.activitiesByKey = activities

        let sampleGuide = PullRequestReviewGuide(
            headSha: pr6528.headSha,
            generatedAt: "2026-12-19T02:00:00Z",
            fileCount: 3,
            stops: [
                PullRequestGuideStop(
                    position: 0,
                    title: "Per-item approval concurrency guard",
                    summary: "InboxViewModel now tracks in-flight approvals per item instead of one global boolean.",
                    attention: PullRequestGuideAttention(kind: .contract, note: "Confirm concurrent taps on distinct items do not drop responses."),
                    excerpts: [
                        PullRequestGuideExcerpt(
                            path: "apps/mobile-ios/Sources/Features/Inbox/InboxViewModel.swift",
                            side: "new",
                            start: 42,
                            end: 47,
                            caption: "Per-item busy set guards duplicate submissions."
                        ),
                    ],
                    notes: [
                        PullRequestGuideNote(title: "Cleanup guarantee", path: "apps/mobile-ios/Sources/Features/Inbox/InboxViewModel.swift", line: 46, body: "`defer` guarantees removal even when `resolve` throws."),
                    ],
                    files: [
                        PullRequestGuideFileRef(path: "apps/mobile-ios/Sources/Features/Inbox/InboxViewModel.swift", note: "Concurrency guard"),
                    ],
                    questions: ["Does cancelling an approval clear its entry from `busyItemIDs`?"]
                ),
                PullRequestGuideStop(
                    position: 1,
                    title: "Route registrations and documentation",
                    summary: "All 13 PR routes register cleanly under `PullRequestsDestinations`.",
                    files: [
                        PullRequestGuideFileRef(path: "apps/mobile-ios/README.md", note: "Updated architecture note"),
                    ]
                ),
            ]
        )
        self.guidesByKey = [
            primaryKey: PullRequestReviewGuideEnvelope(
                enabled: true,
                canWrite: true,
                currentHeadSha: pr6528.headSha,
                guide: sampleGuide,
                runState: .idle
            ),
        ]

        self.threadLinksByThread = [
            "mac-studio|thr-ios-scaffold": [
                ThreadLinkedPullRequestRecord(
                    environmentId: "mac-studio",
                    projectId: "proj-goat",
                    repository: "goat-si/goat",
                    number: 6528,
                    url: pr6528.url,
                    title: pr6528.title,
                    state: .open,
                    isDraft: false,
                    mergeability: .mergeable,
                    author: pr6528.author,
                    checksState: .passing,
                    reviewDecision: .approved,
                    additions: pr6528.additions,
                    deletions: pr6528.deletions,
                    updatedAtMs: pr6528.updatedAtMs,
                    stack: pr6528.stack,
                    depth: 0,
                    source: "branch",
                    isWatching: true
                ),
                ThreadLinkedPullRequestRecord(
                    environmentId: "mac-studio",
                    projectId: "proj-goat",
                    repository: "goat-si/goat",
                    number: 6539,
                    url: pr6539.url,
                    title: pr6539.title,
                    state: .open,
                    isDraft: false,
                    mergeability: .conflicting,
                    author: pr6539.author,
                    checksState: .failing,
                    reviewDecision: .changesRequested,
                    additions: pr6539.additions,
                    deletions: pr6539.deletions,
                    updatedAtMs: pr6539.updatedAtMs,
                    depth: 1,
                    source: "stack",
                    isWatching: false
                ),
            ],
            "mac-studio|thr-keychain": [
                ThreadLinkedPullRequestRecord(
                    environmentId: "mac-studio",
                    projectId: "proj-goat",
                    repository: "goat-si/goat",
                    number: 6528,
                    url: pr6528.url,
                    title: pr6528.title,
                    state: .open,
                    isDraft: false,
                    mergeability: .mergeable,
                    author: pr6528.author,
                    checksState: .passing,
                    reviewDecision: .approved,
                    additions: pr6528.additions,
                    deletions: pr6528.deletions,
                    updatedAtMs: pr6528.updatedAtMs,
                    stack: pr6528.stack,
                    depth: 0,
                    source: "branch",
                    isWatching: true
                ),
            ],
            "cc-linux-01|thr-ci-nightly": [
                ThreadLinkedPullRequestRecord(
                    environmentId: "cc-linux-01",
                    projectId: "proj-pen",
                    repository: "goat-si/pen",
                    number: 6540,
                    url: pr6540.url,
                    title: pr6540.title,
                    state: .open,
                    isDraft: true,
                    mergeability: .mergeable,
                    author: pr6540.author,
                    checksState: .pending,
                    reviewDecision: .reviewRequired,
                    additions: pr6540.additions,
                    deletions: pr6540.deletions,
                    updatedAtMs: pr6540.updatedAtMs,
                    stack: pr6540.stack,
                    depth: 0,
                    source: "branch",
                    isWatching: true
                ),
                ThreadLinkedPullRequestRecord(
                    environmentId: "cc-linux-01",
                    projectId: "proj-pen",
                    repository: "goat-si/pen",
                    number: 6538,
                    url: "https://github.com/goat-si/pen/pull/6538",
                    title: "feat(pen): Reconnect jitter state machine",
                    state: .open,
                    isDraft: false,
                    mergeability: .mergeable,
                    author: pr6540.author,
                    checksState: .passing,
                    reviewDecision: .approved,
                    additions: 94,
                    deletions: 18,
                    updatedAtMs: nowMs - 14_400_000,
                    stack: PullRequestStackPosition(position: 1, total: 2),
                    depth: 1,
                    source: "stack",
                    isWatching: false
                ),
            ],
        ]
    }

    /// Resolves a canonical detail storage key even when navigation came from a PR URL without `projectId`
    /// (RN `useOpenPullRequest.ts:26-42` / `PullRequestLinkParser.route(fromURL:)`).
    func canonicalKey(for target: GoatPullRequestTarget) -> String {
        if detailsByKey[target.storageKey] != nil { return target.storageKey }
        if let repoMatch = detailsByKey.first(where: {
            $0.value.entry.repository.caseInsensitiveCompare(target.repository) == .orderedSame
                && $0.value.entry.number == target.number
        }) {
            return repoMatch.key
        }
        if let numMatch = detailsByKey.first(where: { $0.value.entry.number == target.number }) {
            return numMatch.key
        }
        return target.storageKey
    }
}
