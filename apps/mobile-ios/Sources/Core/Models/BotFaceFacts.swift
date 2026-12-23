import Foundation

/// What a computer says about a bot that its face shows. The shared state function (`BotFaceTrack`) turns it into a face.
/// It holds only times that change with messages and runs, so a running bot does not redraw its row with every log line.
/// Times are epoch milliseconds.
public struct BotFaceFacts: Sendable, Equatable, Hashable {
    /// The bot's own conversation, read from its thread card the way apps/web/src/sidebar/cardShell.ts reads it.
    public struct Conversation: Sendable, Equatable, Hashable {
        /// Only `failed` and `completed` change the face.
        public var status = "idle"
        /// The status of the run going on now, nil when none is.
        public var runStatus: String?
        /// The bot waits for an answer or an approval.
        public var isAsking = false
        public var completedAt: Int64?
        public var userMessageAt: Int64?
        /// The last message of anyone, where the app knows it.
        public var messageAt: Int64?
        public var createdAt: Int64?
        /// Since when the person's message waits for the bot to start.
        public var queuedAt: Int64?

        public init() {}

        var hasFailed: Bool { status == "failed" }
    }

    /// The bot's workers, counted as apps/web/src/face/faceShell.ts counts their cards.
    public struct Work: Sendable, Equatable, Hashable {
        public struct End: Sendable, Equatable, Hashable {
            public var didFail: Bool
            public var at: Int64
        }

        public var waiting = 0
        public var active = 0
        /// The newest worker that ended, when none waits or goes on.
        public var ended: End?
    }

    public var conversation: Conversation?
    public var work: Work?
    /// The computer is being reached.
    public var isConnecting = false

    public init(conversation: Conversation? = nil, work: Work? = nil, isConnecting: Bool = false) {
        self.conversation = conversation
        self.work = work
        self.isConnecting = isConnecting
    }
}

extension BotFaceFacts.Conversation {
    /// What only the host's start_failed_hold writes (packages/goat2-client/src/failedStart.ts).
    private static let failedStartSummary = "The engine could not start. Retry or drop?"

    /// The times are the ones the card parser already read.
    init(card: [String: Any], createdAt: Int64?, userMessageAt: Int64?, completedAt: Int64?, updatedAt: Int64?) {
        let ask = card["needsYou"] as? [String: Any]
        let isFenced = card["fenced"] is [String: Any]
        let activeRunID = card["activeRunId"] as? String ?? ""
        let hasFailedStart = !isFenced && ask?["kind"] as? String == "resend" && ask?["summary"] as? String == Self.failedStartSummary
            && card["latestRunOutcome"] as? String == "failed" && activeRunID.isEmpty
            && (card["openAsks"] as? Int ?? 0) == 0 && (card["openResends"] as? Int ?? 1) <= 1
        let hasNoWorkspace = (card["workspace"] as? [String: Any])?["preparation"] as? String == "failed"
        let status = isFenced || hasFailedStart || hasNoWorkspace ? "failed" : (card["status"] as? String ?? "idle").lowercased()
        let hasAnswered = !(card["latestAnswerExcerpt"] as? String ?? "").isEmpty || card["unread"] as? Bool == true
        let isLive = ["queued", "running", "needs_you"].contains(status)
        let hasRun = isLive || status == "failed" || hasAnswered

        self.init()
        self.status = isLive || status == "failed" ? status : hasAnswered ? "completed" : "idle"
        runStatus = status == "running" ? "running" : status == "needs_you" ? "waiting" : nil
        isAsking = !isFenced && !hasFailedStart && ask?["kind"] is String
        self.completedAt = isLive || !hasRun ? nil : completedAt ?? updatedAt
        self.createdAt = createdAt ?? (isLive ? nil : updatedAt)
        self.userMessageAt = userMessageAt
        queuedAt = status == "queued" ? userMessageAt ?? updatedAt : nil
    }
}

extension BotFaceFacts.Work {
    /// Nil without workers.
    init?(_ workers: [BotFaceFacts.Conversation]) {
        guard !workers.isEmpty else { return nil }
        self.init()
        for worker in workers {
            switch worker.status {
            case "needs_you": waiting += 1
            case "queued", "running": active += 1
            case "failed", "completed":
                guard let at = worker.completedAt, at > ended?.at ?? .min else { continue }
                ended = End(didFail: worker.hasFailed, at: at)
            default: continue
            }
        }
        if waiting > 0 || active > 0 { ended = nil }
    }
}
