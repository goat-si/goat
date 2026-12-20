import Foundation
import Observation

/// Per-PR pending review & comment draft state (RN `usePullRequestReviewDraft`, `pullRequestReviewDrafts.ts`).
public struct PullRequestReviewDraftState: Sendable, Equatable, Codable {
    public var summary: String
    public var comment: String
    public var comments: [PendingReviewComment]
    public var replacingDraftID: String?

    public init(
        summary: String = "",
        comment: String = "",
        comments: [PendingReviewComment] = [],
        replacingDraftID: String? = nil
    ) {
        self.summary = summary
        self.comment = comment
        self.comments = comments
        self.replacingDraftID = replacingDraftID
    }

    public var pendingReviewDraft: PendingReviewDraft {
        get { PendingReviewDraft(summary: summary, comments: comments) }
        set {
            summary = newValue.summary
            comments = newValue.comments
        }
    }

    public var isEmpty: Bool {
        summary.isEmpty && comment.isEmpty && comments.isEmpty && replacingDraftID == nil
    }
}

/// Shared coordinator state across all 13 Pull Request routes in one workspace session.
/// Owns the authoritative `RustPrStoreBridge` (`PrStoreHandle`), persists pending review drafts
/// atomically across app restarts, and keeps file jumps and refresh signals in sync.
@Observable
@MainActor
public final class PullRequestCoordinatorStore {
    public let underlyingClient: any GoatCoreClientProtocol
    public let client: PullRequestRoutingClient
    public let preferences: PullRequestPreferencesStore
    public let prStore = RustPrStoreBridge()

    public private(set) var draftsByKey: [String: PullRequestReviewDraftState] = [:]
    public private(set) var fileJumpByKey: [String: (path: String, token: String)] = [:]
    public private(set) var refreshNonceByKey: [String: Int] = [:]
    public private(set) var listRefreshNonce: Int = 0

    public init(
        client: any GoatCoreClientProtocol,
        routingStore: DevicePullRequestRoutingStore? = nil,
        preferences: PullRequestPreferencesStore = PullRequestPreferencesStore()
    ) {
        self.underlyingClient = client
        self.client = PullRequestRoutingClient(underlying: client, routingStore: routingStore)
        self.preferences = preferences
        if let data = preferences.loadReviewDraftsData(),
           let decoded = try? JSONDecoder().decode([String: PullRequestReviewDraftState].self, from: data) {
            self.draftsByKey = decoded.filter { !$0.value.isEmpty }
        }
    }

    public func draft(for target: GoatPullRequestTarget) -> PullRequestReviewDraftState {
        draftsByKey[target.storageKey] ?? PullRequestReviewDraftState()
    }

    public func updateDraft(for target: GoatPullRequestTarget, _ mutate: (inout PullRequestReviewDraftState) -> Void) {
        var next = draftsByKey[target.storageKey] ?? PullRequestReviewDraftState()
        mutate(&next)
        if next.isEmpty { draftsByKey.removeValue(forKey: target.storageKey) } else { draftsByKey[target.storageKey] = next }
        if let data = try? JSONEncoder().encode(draftsByKey) {
            preferences.saveReviewDraftsData(data)
        }
    }

    public func requestFileJump(for target: GoatPullRequestTarget, path: String, token: String = UUID().uuidString) {
        fileJumpByKey[target.storageKey] = (path: path, token: token)
    }

    public func consumeFileJump(for target: GoatPullRequestTarget, token: String) {
        if fileJumpByKey[target.storageKey]?.token == token {
            fileJumpByKey.removeValue(forKey: target.storageKey)
        }
    }

    public func bumpRefresh(for target: GoatPullRequestTarget) {
        refreshNonceByKey[target.storageKey, default: 0] += 1
        listRefreshNonce += 1
    }

    public func bumpListRefresh() { listRefreshNonce += 1 }
    public func refreshNonce(for target: GoatPullRequestTarget) -> Int { refreshNonceByKey[target.storageKey] ?? 0 }
}

/// Bridges `PullRequestRoutingClient` to Wave 12E's `PRInlineReviewService` for a specific `GoatPullRequestTarget`.
public struct GoatCorePRInlineReviewService: PRInlineReviewService {
    public let client: PullRequestRoutingClient
    public let target: GoatPullRequestTarget
    public let commit: String?

    public init(client: PullRequestRoutingClient, target: GoatPullRequestTarget, commit: String? = nil) {
        self.client = client
        self.target = target
        self.commit = commit
    }

    public init(client: any GoatCoreClientProtocol, target: GoatPullRequestTarget, commit: String? = nil) {
        self.client = PullRequestRoutingClient(underlying: client)
        self.target = target
        self.commit = commit
    }

    public func loadReviewContext(prID: String) async throws -> PRInlineReviewContext {
        async let detailTask = client.loadPullRequestDetailV2(target: target)
        async let diffTask = client.loadPullRequestDiff(target: target, commit: commit, cursor: nil)
        async let activityTask = client.loadPullRequestActivity(target: target)
        let detail = try await detailTask
        let diff = try await diffTask
        let activity = (try? await activityTask) ?? PullRequestActivityRecord()
        return PRInlineReviewContext(
            prID: prID, number: target.number, repository: target.repository, title: detail.entry.title,
            headSHA: diff.headSha.isEmpty ? detail.entry.headSha : diff.headSha,
            files: diff.files, threads: activity.discussions.map(\.thread),
            permissions: detail.capabilities.reviewPermissions
        )
    }

    public func submitReview(prID: String, submission: PRReviewSubmission) async throws {
        try await client.submitPullRequestReview(target: target, submission: submission)
    }

    public func replyToThread(prID: String, threadID: String, body: String) async throws -> ReviewThreadComment {
        try await client.replyToPullRequestThread(target: target, threadID: threadID, body: body)
    }

    public func setThreadResolved(prID: String, threadID: String, resolved: Bool) async throws -> ReviewThread {
        try await client.setPullRequestThreadResolution(target: target, threadID: threadID, resolved: resolved)
    }
}
