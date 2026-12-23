import Foundation

/// What arrives for one bot chat, from before its first page is asked for until its stream ends. Between the page and the
/// stream nothing is lost: it is kept here and given to the stream.
final class LiveBotChatFeed: @unchecked Sendable {
    typealias Continuation = AsyncThrowingStream<GoatBotStreamEvent, any Error>.Continuation
    private static let maxWaiting = 256
    private static let askAgainAfter: Duration = .seconds(3)

    let botID: String
    let chatID: String
    /// Asks the computer for a reply from its start. False when there is no stream to ask on.
    private let askForWhole: @Sendable (_ itemID: String) -> Bool
    private let lock = NSLock()
    /// The computers whose thread changes belong to this chat: the bot's own and the one that relays it.
    private var environmentIDs: [String]
    private var observer: (any NSObjectProtocol)?
    private var reply = GoatBotLiveReply()
    private var lastRevision: UInt64 = 0
    private var asked: (itemID: String, at: ContinuousClock.Instant)?
    private var hasPage = false
    private var waiting: [GoatBotStreamEvent] = []
    private var needsReload = false
    private var stream: Continuation?
    private var reloads: GoatBotChatReloads?

    init(
        botID: String, chatID: String, target: LiveGoatCoreClient.ConfirmedBotTarget,
        askForWhole: @escaping @Sendable (_ itemID: String) -> Bool
    ) {
        self.botID = botID
        self.chatID = chatID
        self.askForWhole = askForWhole
        environmentIDs = [target.transportEnvironmentID, target.botEnvironmentID]
        observer = NotificationCenter.default.addObserver(forName: .goatLiveThreadDidChange, object: nil, queue: nil) { [weak self] note in
            self?.receive(note.userInfo)
        }
    }

    deinit { if let observer { NotificationCenter.default.removeObserver(observer) } }

    func setTarget(_ target: LiveGoatCoreClient.ConfirmedBotTarget) {
        lock.withLock { environmentIDs = [target.transportEnvironmentID, target.botEnvironmentID] }
    }

    /// The reply so far, for a page that was just read.
    func replyText() -> String? { lock.withLock { reply.isReadable ? reply.text : nil } }

    // MARK: Pages

    /// The first page, with the reply as it is now. What arrives from here on waits for the stream.
    func open(_ snapshot: GoatBotChatSnapshot) -> GoatBotChatSnapshot {
        lock.withLock {
            hasPage = true
            waiting = []
            for case .snapshot(let merged) in reply.merge(snapshot) { return merged }
            return snapshot
        }
    }

    func deliver(_ snapshot: GoatBotChatSnapshot) {
        lock.withLock { emit(reply.merge(snapshot)) }
    }

    // MARK: Stream

    func attach(_ continuation: Continuation, reloads next: GoatBotChatReloads, readsAtOnce: Bool) {
        let reloadsNow = lock.withLock { () -> Bool in
            stream = continuation
            reloads = next
            hasPage = true
            waiting.forEach { continuation.yield($0) }
            waiting = []
            defer { needsReload = false }
            return needsReload
        }
        if readsAtOnce || reloadsNow { next.request(after: .zero) }
    }

    func end() {
        let (token, running) = lock.withLock { () -> ((any NSObjectProtocol)?, GoatBotChatReloads?) in
            defer { observer = nil; reloads = nil; stream = nil; waiting = [] }
            return (observer, reloads)
        }
        if let token { NotificationCenter.default.removeObserver(token) }
        running?.end()
    }

    private func reload() {
        let running = lock.withLock { () -> GoatBotChatReloads? in
            if reloads == nil { needsReload = true }
            return reloads
        }
        running?.request()
    }

    /// Under the lock, so the stream gets events in the order they were made.
    private func emit(_ events: [GoatBotStreamEvent]) {
        if let stream {
            events.forEach { stream.yield($0) }
        } else if hasPage {
            waiting += events
            // Nobody took them. The next page has all of it.
            if waiting.count > Self.maxWaiting { waiting = []; needsReload = true }
        }
    }

    // MARK: Changes

    private func receive(_ info: [AnyHashable: Any]?) {
        guard isForThisChat(info) else { return }
        guard let text = info?["deltaText"] as? String, let isFinal = info?["deltaIsFinal"] as? Bool else { return reload() }
        let revision = Self.number(info?["deltaRevision"]) ?? 0
        let itemID = (info?["deltaItemId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let piece = GoatBotReplyPiece(
            itemID: itemID?.isEmpty == false ? itemID : nil, offset: Self.number(info?["deltaOffsetUtf16"]).map { Int(clamping: $0) },
            text: text, isFinal: isFinal
        )
        let isMissingText = lock.withLock { () -> Bool in
            guard revision == 0 || revision > lastRevision else { return false }
            lastRevision = max(lastRevision, revision)
            emit(reply.receive(piece, now: Date()))
            if !reply.isIncomplete { asked = nil }
            return reply.isIncomplete
        }
        if isMissingText { recover(piece) }
        if isFinal { reload() }
    }

    private func recover(_ piece: GoatBotReplyPiece) {
        let isAsked = lock.withLock { asked.map { $0.itemID == piece.itemID && ContinuousClock.now - $0.at < Self.askAgainAfter } ?? false }
        if isAsked { return }
        if let itemID = piece.itemID, askForWhole(itemID) {
            lock.withLock { asked = (itemID, .now) }
            return
        }
        // Nobody to ask: the page has the reply once it is finished.
        reload()
    }

    private func isForThisChat(_ info: [AnyHashable: Any]?) -> Bool {
        let environments = lock.withLock { environmentIDs }
        if let scoped = (info?["threadId"] as? String).flatMap(HostScopedThreadID.parse),
           scoped.threadID == chatID, environments.contains(scoped.environmentID) { return true }
        guard info?["rawThreadId"] as? String == chatID, let environmentID = info?["environmentId"] as? String else { return false }
        return environments.contains(environmentID)
    }

    private static func number(_ value: Any?) -> UInt64? { (value as? UInt64) ?? (value as? NSNumber)?.uint64Value }
}

/// The bot chats that wait for their stream, and the name the computer gave each open thread stream.
final class LiveBotChatFeeds: @unchecked Sendable {
    private static let maxWaiting = 4
    private static let maxNames = 64
    private let lock = NSLock()
    private var waiting: [LiveBotChatFeed] = []
    private var names: [String: [String: String]] = [:]

    func hold(_ feed: LiveBotChatFeed) {
        let dropped = lock.withLock { () -> [LiveBotChatFeed] in
            let same = waiting.filter { $0.botID == feed.botID && $0.chatID == feed.chatID }
            waiting.removeAll { old in same.contains { $0 === old } }
            waiting.append(feed)
            let extra = waiting.prefix(max(0, waiting.count - Self.maxWaiting))
            waiting.removeFirst(extra.count)
            return same + extra
        }
        dropped.forEach { $0.end() }
    }

    func take(botID: String, chatID: String) -> LiveBotChatFeed? {
        lock.withLock {
            guard let index = waiting.firstIndex(where: { $0.botID == botID && $0.chatID == chatID }) else { return nil }
            return waiting.remove(at: index)
        }
    }

    func drop(_ feed: LiveBotChatFeed) {
        lock.withLock { waiting.removeAll { $0 === feed } }
        feed.end()
    }

    // MARK: Stream names

    private static func key(threadID: String, nodeID: String?) -> String { "\(nodeID ?? "")|\(threadID)" }

    /// Every stream starts with "thread_caught_up", which names it.
    func noteStream(_ frame: [String: Any], environmentID: String) {
        guard let subID = LiveGoatCoreClientBotSettingsStore.nonEmpty(frame["subId"]),
              let threadID = LiveGoatCoreClientBotSettingsStore.nonEmpty(frame["threadId"]) else { return }
        let nodeID = LiveGoatCoreClientBotSettingsStore.nonEmpty((frame["machine"] as? [String: Any])?["nodeId"])
        lock.withLock {
            if names[environmentID, default: [:]].count >= Self.maxNames { names[environmentID] = [:] }
            names[environmentID, default: [:]][Self.key(threadID: threadID, nodeID: nodeID)] = subID
        }
    }

    func streamName(environmentID: String, threadID: String, nodeID: String?) -> String? {
        lock.withLock { names[environmentID]?[Self.key(threadID: threadID, nodeID: nodeID)] }
    }

    /// A new connection names its streams anew.
    func clear(environmentID: String) { lock.withLock { names[environmentID] = nil } }
}
