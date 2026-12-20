import Foundation

/// Deterministic actor-backed preview & test service seeded with explicit board snapshots.
///
/// Throws `ThreadBoardError.boardUnavailable` for unknown thread IDs unless `allowGeneratedFallback`
/// is explicitly enabled for Xcode previews.
public actor PreviewThreadBoardService: ThreadBoardServiceProtocol {
    private var snapshotsByThreadID: [String: ThreadBoardSnapshot]
    private var requestLogByClientID: [String: ThreadBoardPost] = [:]
    private var readSeqByBoardID: [String: Int] = [:]
    private var subscribersByBoardID: [String: [UUID: AsyncStream<ThreadBoardLiveUpdate>.Continuation]] = [:]
    private let allowGeneratedFallback: Bool

    public init(
        snapshots: [ThreadBoardSnapshot] = [PreviewThreadBoardService.sampleSnapshot()],
        allowGeneratedFallback: Bool = false
    ) {
        var map: [String: ThreadBoardSnapshot] = [:]
        for snapshot in snapshots {
            map[snapshot.threadID] = snapshot
        }
        self.snapshotsByThreadID = map
        self.allowGeneratedFallback = allowGeneratedFallback
    }

    public func lastReadSeq(for boardID: String) -> Int {
        readSeqByBoardID[boardID] ?? 0
    }

    public func fetchBoard(threadID: String) async throws -> ThreadBoardSnapshot {
        if let existing = snapshotsByThreadID[threadID] {
            return existing
        }
        guard allowGeneratedFallback else {
            throw ThreadBoardError.boardUnavailable
        }
        let generated = PreviewThreadBoardService.sampleSnapshot(threadID: threadID)
        snapshotsByThreadID[threadID] = generated
        return generated
    }

    public func postMessage(
        boardID: String,
        draft: ThreadBoardPostDraft,
        clientRequestID: String
    ) async throws -> ThreadBoardPost {
        let trimmed = draft.body.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw ThreadBoardError.emptyMessage
        }
        if let existing = requestLogByClientID[clientRequestID] {
            return existing
        }
        guard let (threadID, snapshot) = snapshotsByThreadID.first(where: { $0.value.boardID == boardID }) else {
            throw ThreadBoardError.boardUnavailable
        }
        guard !snapshot.isReadOnly else {
            throw ThreadBoardError.readOnly
        }
        let nextSeq = max(snapshot.highWaterSeq, snapshot.posts.map(\.seq).max() ?? 0) + 1
        let post = ThreadBoardPost(
            id: "evt_\(nextSeq)_\(clientRequestID.prefix(6))",
            seq: nextSeq,
            authorID: "owner",
            authorName: "@owner",
            kind: draft.isUrgent ? .urgent : draft.kind,
            body: trimmed,
            channel: draft.channel,
            timestampLabel: "Just now",
            isUrgent: draft.isUrgent,
            isResolved: false,
            replyToSeq: draft.replyToSeq
        )
        requestLogByClientID[clientRequestID] = post
        snapshotsByThreadID[threadID] = snapshot.with(posts: snapshot.posts + [post], highWaterSeq: nextSeq)
        broadcast(.postUpserted(post), to: boardID)
        return post
    }

    public func resolvePost(boardID: String, postID: String) async throws -> ThreadBoardPost {
        guard let (threadID, snapshot) = snapshotsByThreadID.first(where: { $0.value.boardID == boardID }) else {
            throw ThreadBoardError.boardUnavailable
        }
        guard !snapshot.isReadOnly, snapshot.canResolve else {
            throw ThreadBoardError.forbidden
        }
        guard let index = snapshot.posts.firstIndex(where: { $0.id == postID }) else {
            throw ThreadBoardError.postNotFound
        }
        var updatedPosts = snapshot.posts
        let resolved = updatedPosts[index].resolving()
        updatedPosts[index] = resolved
        snapshotsByThreadID[threadID] = snapshot.with(posts: updatedPosts)
        broadcast(.postUpserted(resolved), to: boardID)
        return resolved
    }

    public func markRead(boardID: String, seq: Int) async throws {
        guard snapshotsByThreadID.values.contains(where: { $0.boardID == boardID }) else {
            throw ThreadBoardError.boardUnavailable
        }
        let next = max(readSeqByBoardID[boardID] ?? 0, seq)
        readSeqByBoardID[boardID] = next
        broadcast(.readReceipt(seq: next), to: boardID)
    }

    public func subscribeUpdates(boardID: String) async -> AsyncStream<ThreadBoardLiveUpdate> {
        let token = UUID()
        return AsyncStream { continuation in
            var map = subscribersByBoardID[boardID] ?? [:]
            map[token] = continuation
            subscribersByBoardID[boardID] = map
            continuation.onTermination = { [weak self] _ in
                Task { await self?.removeSubscriber(token: token, boardID: boardID) }
            }
        }
    }

    private func removeSubscriber(token: UUID, boardID: String) {
        subscribersByBoardID[boardID]?.removeValue(forKey: token)
    }

    private func broadcast(_ update: ThreadBoardLiveUpdate, to boardID: String) {
        guard let listeners = subscribersByBoardID[boardID] else { return }
        for continuation in listeners.values {
            continuation.yield(update)
        }
    }

    public static func sampleSnapshot(threadID: String = "thr_wave11c_ios") -> ThreadBoardSnapshot {
        ThreadBoardSnapshot(
            boardID: "brd_\(threadID)",
            threadID: threadID,
            title: "Wave 11C Release Board",
            goal: ThreadBoardGoal(
                title: "Ship iOS Voice, Find, and Thread Board",
                summary: "Verify Swift 6 strict concurrency, Recessed Precision contrast, and stacked PR readiness."
            ),
            outcomes: [
                ThreadBoardOutcome(
                    id: "out_voice",
                    text: "Monochrome voice input bar with AVFoundation guard",
                    status: .done,
                    channel: "ios",
                    latestSeq: 12
                ),
                ThreadBoardOutcome(
                    id: "out_find",
                    text: "Unicode and Hangul in-thread conversation search",
                    status: .working,
                    channel: "ios",
                    latestSeq: 14
                ),
                ThreadBoardOutcome(
                    id: "out_board",
                    text: "Multi-agent escalations and stale-load guard",
                    status: .needsYou,
                    channel: "main",
                    latestSeq: 15
                ),
            ],
            members: [
                ThreadBoardMember(
                    id: "bmb_ios_lane",
                    alias: "ios-lane",
                    threadTitle: "iOS Native Lane",
                    hostName: "mac-studio",
                    status: .working,
                    isActive: true,
                    lastReadSeq: 15
                ),
                ThreadBoardMember(
                    id: "bmb_qa_gate",
                    alias: "qa-gate",
                    threadTitle: "Xcode Gate",
                    hostName: "mbp-hub",
                    status: .needsYou,
                    isActive: true,
                    lastReadSeq: 14
                ),
                ThreadBoardMember(
                    id: "bmb_design",
                    alias: "design-audit",
                    threadTitle: "Design Audit",
                    hostName: "mac-studio",
                    status: .done,
                    isActive: true,
                    lastReadSeq: 15
                ),
            ],
            posts: [
                ThreadBoardPost(
                    id: "evt_12",
                    seq: 12,
                    authorID: "bmb_ios_lane",
                    authorName: "iOS Native Lane",
                    kind: .update,
                    body: "Voice metering normalization matches RN -60 dB noise floor and 64-sample rolling buffer.",
                    channel: "ios",
                    timestampLabel: "8m ago",
                    isUrgent: false,
                    isResolved: false
                ),
                ThreadBoardPost(
                    id: "evt_14",
                    seq: 14,
                    authorID: "bmb_qa_gate",
                    authorName: "Xcode Gate",
                    kind: .urgent,
                    body: "Confirm microphone permission denied recovery routes directly to iOS Settings before TestFlight cut.",
                    channel: "main",
                    timestampLabel: "3m ago",
                    isUrgent: true,
                    isResolved: false
                ),
                ThreadBoardPost(
                    id: "evt_15",
                    seq: 15,
                    authorID: "bmb_design",
                    authorName: "Design Audit",
                    kind: .question,
                    body: "Should resolved urgent escalations remain visible under the Resolved filter chip?",
                    channel: "main",
                    timestampLabel: "1m ago",
                    isUrgent: false,
                    isResolved: false,
                    replyToSeq: 14
                ),
                ThreadBoardPost(
                    id: "evt_11",
                    seq: 11,
                    authorID: "bmb_design",
                    authorName: "Design Audit",
                    kind: .done,
                    body: "Verified 2x Light and Dark contrast tokens against Recessed Precision palette.",
                    channel: "main",
                    timestampLabel: "14m ago",
                    isUrgent: false,
                    isResolved: true
                ),
            ],
            channels: ["main", "ios"],
            isReadOnly: false,
            canResolve: true,
            highWaterSeq: 15
        )
    }
}
