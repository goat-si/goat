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
        /// How it counts for the bot it works for. A worker that could not start is a question there.
        public var asWorker: Worker?

        public enum Worker: Sendable { case waiting, active, failed, completed, stopped }

        public init() {}

        var hasFailed: Bool { status == "failed" }

        /// What the end of a run means for the face, on a card as in an open chat. Only a run that completed is one to be
        /// happy about. One that a person or the computer stopped, or whose end is not known, leaves the face at rest.
        static func status(afterRunThat outcome: String?) -> String {
            switch outcome?.lowercased() {
            case "completed": "completed"
            case "failed": "failed"
            default: "idle"
            }
        }
    }

    /// The bot's workers, counted as apps/web/src/face/faceShell.ts counts their cards.
    public struct Work: Sendable, Equatable, Hashable {
        public struct End: Sendable, Equatable, Hashable {
            public var didFail: Bool
            public var at: Int64
            /// Neither done nor failed. The bot does not celebrate it.
            public var wasStopped = false
        }

        /// Whether any does. How many would redraw the row and say nothing new.
        public var isWaiting = false
        public var isActive = false
        /// The newest worker that ended, when none waits or goes on.
        public var ended: End?
    }

    public var conversation: Conversation?
    public var work: Work?
    /// The computer is being reached.
    public var isConnecting = false
    /// The computer is not there. The bot was saved, and its face is still.
    public var isAway = false

    public init(conversation: Conversation? = nil, work: Work? = nil, isConnecting: Bool = false, isAway: Bool = false) {
        self.conversation = conversation
        self.work = work
        self.isConnecting = isConnecting
        self.isAway = isAway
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
        let outcome = card["latestRunOutcome"] as? String ?? ""
        // A run can be stopped before it wrote anything.
        let hasRun = isLive || status == "failed" || hasAnswered || !outcome.isEmpty
        let hasCompleted = hasAnswered && Self.status(afterRunThat: outcome) == "completed"

        self.init()
        self.status = isLive || status == "failed" ? status : hasCompleted ? "completed" : "idle"
        runStatus = status == "running" ? "running" : status == "needs_you" ? "waiting" : nil
        isAsking = !isFenced && !hasFailedStart && ask?["kind"] is String
        self.completedAt = isLive || !hasRun ? nil : completedAt ?? updatedAt
        self.createdAt = createdAt ?? (isLive ? nil : updatedAt)
        self.userMessageAt = userMessageAt
        queuedAt = status == "queued" ? userMessageAt ?? updatedAt : nil
        asWorker = switch (card["status"] as? String ?? "").lowercased() {
        case "needs_you": .waiting
        case "queued", "running": .active
        case "failed": .failed
        default: hasCompleted ? .completed : hasRun ? .stopped : nil
        }
    }
}

extension BotFaceFacts.Work {
    /// Nil without workers.
    init?(_ workers: [BotFaceFacts.Conversation]) {
        guard !workers.isEmpty else { return nil }
        self.init()
        for worker in workers {
            switch worker.asWorker {
            case .waiting: isWaiting = true
            case .active: isActive = true
            case .failed, .completed, .stopped:
                guard let at = worker.completedAt else { continue }
                let didFail = worker.asWorker == .failed
                // Of two that ended together the failed one counts, whatever order they come in.
                if ended.map({ at > $0.at || at == $0.at && didFail }) ?? true {
                    ended = End(didFail: didFail, at: at, wasStopped: worker.asWorker == .stopped)
                }
            case nil: continue
            }
        }
        if isWaiting || isActive { ended = nil }
    }
}

extension [BotRosterItem] {
    /// Saved bots say whether their computer is being reached or away.
    func withReach(of machines: [MachineSummary]) -> [BotRosterItem] {
        let away = Dictionary(machines.filter { !$0.status.countsAsOnline }.map { ($0.id, $0.status) }, uniquingKeysWith: { first, _ in first })
        return map { bot in
            guard let status = away[bot.machineID] else { return bot }
            var bot = bot
            bot.faceFacts = BotFaceFacts(isConnecting: status == .connecting, isAway: status != .connecting)
            return bot
        }
    }
}
