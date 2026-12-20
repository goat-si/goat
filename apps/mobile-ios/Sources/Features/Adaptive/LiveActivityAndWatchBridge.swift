// Local agent activity coordinator. This path stays after the mechanical split.
// Port of origin/goat2:apps/mobile/src/features/agent-awareness/localAgentActivityRuntime.ts
// and origin/goat2:apps/mobile/src/features/agent-awareness/localAgentActivityApp.ts.

import Foundation

// MARK: - Coordinator

@MainActor
public final class LocalAgentActivityCoordinator {
    public private(set) var lastWatchSnapshot: WatchSnapshotInput?

    private let liveActivity: any LiveActivityPublishing
    private let watch: GoatWatchCompanionBridge?
    private let liveActivitySupported: @MainActor () -> Bool
    private let hasLiveActivity: @MainActor () -> Bool
    private let now: @MainActor () -> Date
    private let newToken: @MainActor () -> String
    private let respondToApproval: @MainActor (LocalApprovalRef, String) async throws -> Void

    private var stopped = false
    private var cardShown: Bool
    private var lastWatchKey: WatchSnapshotInput?
    private var issuer = WatchApprovalTokenIssuer()
    private var approvalReplies: WatchApprovalReplyHandler?

    public init(
        liveActivity: any LiveActivityPublishing,
        watch: GoatWatchCompanionBridge? = nil,
        liveActivitySupported: @escaping @MainActor () -> Bool,
        hasLiveActivity: @escaping @MainActor () -> Bool,
        now: @escaping @MainActor () -> Date,
        newToken: @escaping @MainActor () -> String,
        respondToApproval: @escaping @MainActor (LocalApprovalRef, String) async throws -> Void
    ) {
        self.liveActivity = liveActivity
        self.watch = watch
        self.liveActivitySupported = liveActivitySupported
        self.hasLiveActivity = hasLiveActivity
        self.now = now
        self.newToken = newToken
        self.respondToApproval = respondToApproval
        self.cardShown = liveActivitySupported() && hasLiveActivity()
        self.approvalReplies = nil
        guard let watch else { return }
        let handler = WatchApprovalReplyHandler(
            now: { [weak self] in
                let date: Date
                if let self {
                    date = await self.currentDate()
                } else {
                    date = Date()
                }
                return Int64(date.timeIntervalSince1970 * 1000)
            },
            onApprovalDecision: { [weak self] reply in
                guard let self else { throw WatchApprovalClosedError() }
                try await self.handleWatchDecision(reply)
            }
        )
        approvalReplies = handler
        watch.startListening(handler: handler, onOutcome: { _ in })
    }

    public func publish(_ input: LocalAgentActivityInput) async {
        guard !stopped else { return }
        let nowDate = now()
        let activity = LocalAgentActivity.build(threads: input.threads, now: nowDate)
        let decision = LiveActivityCardPolicy.decide(
            content: activity,
            preference: input.liveActivitiesEnabled,
            supported: liveActivitySupported(),
            cardShown: cardShown
        )
        cardShown = decision.cardShown
        switch decision.action {
        case .none:
            break
        case .end(let policy):
            await liveActivity.clear(policy)
        case .publish(let content):
            await liveActivity.publish(content)
        }
        let actions = issuer.reissue(input.approvals, newToken: { self.newToken() })
        let snapshot = LocalAgentActivity.watchSnapshot(activity: activity, approvals: actions, now: nowDate)
        lastWatchSnapshot = snapshot
        guard let watch else { return }
        var comparable = snapshot
        comparable.updatedAtMs = 0
        if lastWatchKey == comparable {
            return
        }
        lastWatchKey = comparable
        _ = await watch.syncSnapshot(snapshot)
    }

    public func appDidEnterBackground() async {
        await liveActivity.flush()
    }

    public func appDidBecomeActive(_ input: LocalAgentActivityInput) async {
        lastWatchKey = nil
        await publish(input)
    }

    public func handleWatchDecision(_ reply: WatchApprovalReply) async throws {
        if stopped {
            throw WatchApprovalNotWaitingError()
        }
        guard let ref = issuer.action(matching: reply) else {
            throw WatchApprovalNotWaitingError()
        }
        try await respondToApproval(ref, reply.decision.hostDecision)
    }

    public func stop() {
        guard !stopped else { return }
        stopped = true
        issuer = WatchApprovalTokenIssuer()
        approvalReplies = nil
        watch?.dispose()
    }

    private func currentDate() -> Date {
        now()
    }
}
