import Foundation
import Observation

/// Per-PR pending review & comment draft state (RN `usePullRequestReviewDraft`, `pullRequestReviewDrafts.ts`).
public struct PullRequestReviewDraftState: Sendable, Equatable {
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

private struct PersistedReviewComment: Codable {
    let id: String
    let path: String
    let oldPath: String?
    let positionKind: String
    let oldLine: Int?
    let newLine: Int?
    let side: String
    let headSHA: String
    let code: String
    let body: String

    init(from comment: PendingReviewComment) {
        self.id = comment.id
        self.path = comment.path
        self.oldPath = comment.oldPath
        self.headSHA = comment.headSHA
        self.code = comment.code
        self.body = comment.body
        switch comment.position {
        case .added(let newLine):
            self.positionKind = "added"; self.oldLine = nil; self.newLine = newLine; self.side = "right"
        case .deleted(let oldLine):
            self.positionKind = "deleted"; self.oldLine = oldLine; self.newLine = nil; self.side = "left"
        case .context(let oldLine, let newLine, let side):
            self.positionKind = "context"; self.oldLine = oldLine; self.newLine = newLine; self.side = side.rawValue
        }
    }

    func toPendingReviewComment() -> PendingReviewComment? {
        let position: ReviewPosition
        switch positionKind {
        case "added":
            guard let newLine else { return nil }
            position = .added(newLine: newLine)
        case "deleted":
            guard let oldLine else { return nil }
            position = .deleted(oldLine: oldLine)
        default:
            guard let oldLine, let newLine else { return nil }
            let diffSide = ReviewDiffSide(rawValue: side) ?? .right
            position = .context(oldLine: oldLine, newLine: newLine, side: diffSide)
        }
        return PendingReviewComment(
            id: id, path: path, oldPath: oldPath, position: position,
            headSHA: headSHA, code: code, body: body
        )
    }
}

private struct PersistedReviewDraftState: Codable {
    let summary: String
    let comment: String
    let comments: [PersistedReviewComment]
    let replacingDraftID: String?

    init(from state: PullRequestReviewDraftState) {
        self.summary = state.summary
        self.comment = state.comment
        self.comments = state.comments.map(PersistedReviewComment.init(from:))
        self.replacingDraftID = state.replacingDraftID
    }

    func toDraftState() -> PullRequestReviewDraftState {
        PullRequestReviewDraftState(
            summary: summary,
            comment: comment,
            comments: comments.compactMap { $0.toPendingReviewComment() },
            replacingDraftID: replacingDraftID
        )
    }
}

/// Shared coordinator state across all 13 Pull Request routes in one workspace session.
/// Persists pending review drafts atomically across app restarts (P6G4-10, RN `usePullRequestReviewDraft.ts`)
/// and keeps file jump requests, filter search selections and refresh signals in sync.
@Observable
@MainActor
public final class PullRequestCoordinatorStore {
    public let underlyingClient: any GoatCoreClientProtocol
    public let client: PullRequestRoutingClient
    public let preferences: PullRequestPreferencesStore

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
           let decoded = try? JSONDecoder().decode([String: PersistedReviewDraftState].self, from: data) {
            var restored: [String: PullRequestReviewDraftState] = [:]
            for (key, value) in decoded {
                let state = value.toDraftState()
                if !state.isEmpty { restored[key] = state }
            }
            self.draftsByKey = restored
        }
    }

    public func draft(for target: GoatPullRequestTarget) -> PullRequestReviewDraftState {
        draftsByKey[target.storageKey] ?? PullRequestReviewDraftState()
    }

    public func updateDraft(for target: GoatPullRequestTarget, _ mutate: (inout PullRequestReviewDraftState) -> Void) {
        var next = draftsByKey[target.storageKey] ?? PullRequestReviewDraftState()
        mutate(&next)
        if next.isEmpty {
            draftsByKey.removeValue(forKey: target.storageKey)
        } else {
            draftsByKey[target.storageKey] = next
        }
        persistDrafts()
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

    public func bumpListRefresh() {
        listRefreshNonce += 1
    }

    public func refreshNonce(for target: GoatPullRequestTarget) -> Int {
        refreshNonceByKey[target.storageKey] ?? 0
    }

    private func persistDrafts() {
        let encodedMap = draftsByKey.mapValues(PersistedReviewDraftState.init(from:))
        if let data = try? JSONEncoder().encode(encodedMap) {
            preferences.saveReviewDraftsData(data)
        }
    }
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
            prID: prID,
            number: target.number,
            repository: target.repository,
            title: detail.entry.title,
            headSHA: diff.headSha.isEmpty ? detail.entry.headSha : diff.headSha,
            files: diff.files,
            threads: activity.discussions.map(\.thread),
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
