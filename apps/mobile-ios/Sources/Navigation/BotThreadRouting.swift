import Foundation

/// A bot's own conversation: its session thread or one of its chat tabs.
struct BotConversation: Equatable, Sendable {
    let botID: String
    let machineID: String
    /// The thread's own ID, without a computer in front.
    let threadID: String
    /// The roster lists it now. False for a card of a chat the roster does not have yet.
    var isOpenChat = true

    var route: GoatRoute { .goatBot(botId: botID, rosterEnvironmentId: machineID.isEmpty ? nil : machineID) }
}

enum BotThreadResolution: Equatable {
    case bot(BotConversation)
    /// Bots or threads on more than one computer have this ID, and nothing says which one is meant.
    case ambiguous
    case thread
    /// The app just started and does not know this computer's bots yet.
    case unknown
}

/// Tells the navigator which threads are a bot's own conversation.
@MainActor
protocol BotThreadRouting: AnyObject {
    func botThreadResolution(of ref: GoatThreadRef) -> BotThreadResolution
    /// Whether the route shows the bot of this conversation.
    func shows(_ route: GoatRoute, botOf conversation: BotConversation) -> Bool
}

/// Decides from what the phone already holds, so nothing is requested. A thread a bot only started is never its conversation: neither
/// the parent, the launcher nor the kind of work is read here.
struct BotThreadResolver {
    let bots: [BotRosterItem]
    let threads: [ThreadSummary]
    let machines: [MachineSummary]
    /// The app's ID of a computer that a host names by its Pen node ID.
    var pairedID: (String) -> String = { $0 }
    /// The roster is the one saved by the last launch, or there is none yet.
    var isStarting = false

    func resolve(_ ref: GoatThreadRef) -> BotThreadResolution {
        let place = Self.place(of: ref.threadId, on: ref.environmentId)
        guard !place.raw.isEmpty else { return .thread }
        let named = canonical(place.machine)
        // A hub can list the bot of another computer under its own ID, with the other computer in the thread's ID.
        let holders = bots.filter { bot in
            bot.conversationIDs.contains { id in
                let home = Self.place(of: id, on: bot.machineID)
                return home.raw == place.raw && (named.isEmpty || canonical(home.machine) == named)
            }
        }
        let cards = threads.filter { card in
            let home = Self.place(of: card.id, on: card.machineID)
            return home.raw == place.raw && (named.isEmpty || canonical(home.machine) == named)
        }
        if named.isEmpty {
            let isBots = !holders.isEmpty || cards.contains(where: Self.isBotCard)
            let places = Set(holders.map { canonical($0.machineID) } + cards.map { canonical(Self.place(of: $0.id, on: $0.machineID).machine) })
            if isBots, places.count > 1 { return .ambiguous }
        }
        if let bot = holders.first {
            return .bot(BotConversation(botID: bot.id, machineID: bot.machineID, threadID: place.raw))
        }
        // Bot Chat has no tab for a closed chat and would show another one. Its thread can still be read.
        let isClosed = bots.contains { bot in
            bot.closedChatThreadIDs.contains { id in
                let home = Self.place(of: id, on: bot.machineID)
                return home.raw == place.raw && (named.isEmpty || canonical(home.machine) == named)
            }
        }
        if isClosed { return .thread }
        if let bot = cards.first(where: Self.isBotCard).flatMap(owner) {
            return .bot(BotConversation(botID: bot.id, machineID: bot.machineID, threadID: place.raw, isOpenChat: false))
        }
        guard isStarting else { return .thread }
        let known = bots.filter { named.isEmpty || canonical($0.machineID) == named }
        return known.contains { !$0.chatThreadIDs.isEmpty } ? .thread : .unknown
    }

    func shows(_ route: GoatRoute, botOf conversation: BotConversation) -> Bool {
        guard case .goatBot(let botID, let environmentID) = route else { return false }
        let home = canonical(conversation.machineID)
        let raw = HostScopedThreadID.rawThreadID(from: conversation.botID)
        func matches(_ bot: BotRosterItem) -> Bool {
            guard let botID, !botID.isEmpty else { return mainBot(on: canonical(bot.machineID))?.id == bot.id }
            return HostScopedThreadID.rawThreadID(from: bot.id) == HostScopedThreadID.rawThreadID(from: botID)
        }
        let shown = bots.filter(matches)
        guard shown.contains(where: { canonical($0.machineID) == home && HostScopedThreadID.rawThreadID(from: $0.id) == raw }) else { return false }
        if let environmentID, !environmentID.isEmpty { return canonical(environmentID) == home }
        // The chat on screen chose its computer when it opened, so with several nobody can say here which one it is.
        return Set(shown.map { canonical($0.machineID) }).count == 1
    }

    // MARK: - Parts

    private static func place(of threadID: String, on environmentID: String) -> (machine: String, raw: String) {
        let parsed = ComposerRemoteThreadIDParser.parse(threadID)
        let node = parsed.remoteNodeID.map { $0.removingPercentEncoding ?? $0 }
        return (node ?? parsed.scopedEnvironmentID ?? environmentID, parsed.rawThreadID)
    }

    /// A side chat of a bot's conversation has its own page. A channel's conversation, for example in Slack, is a bot thread too, but Bot
    /// Chat has no tab for it. The host puts it below the bot's session, and the bot's own chats below nothing.
    private static func isBotCard(_ card: ThreadSummary) -> Bool {
        card.botSession == true && card.sideChatOfThreadID?.isEmpty != false
            && card.parentThreadID?.isEmpty != false && !isChannelConversation(card.id)
    }

    /// `is_external_channel_thread_id` in `goat2-contracts`. A card from a search has no parent, so the ID is read too.
    private static func isChannelConversation(_ threadID: String) -> Bool {
        let raw = HostScopedThreadID.rawThreadID(from: threadID)
        return ["thr_slack_", "thr_discord_", "thr_telegram_", "thr_sidecar_"].contains(where: raw.hasPrefix)
    }

    /// The bot of a card no roster entry holds, such as a chat tab the roster does not have yet.
    private func owner(of card: ThreadSummary) -> BotRosterItem? {
        let machine = canonical(Self.place(of: card.id, on: card.machineID).machine)
        let local = bots.filter { canonical($0.machineID) == machine }
        guard let botID = card.botID else { return local.count == 1 ? local[0] : nil }
        return local.first { HostScopedThreadID.rawThreadID(from: $0.id) == botID }
            ?? (CrossThreadBot.isMainID(botID) ? local.first(where: Self.isMain) : nil)
    }

    private func mainBot(on machine: String) -> BotRosterItem? {
        let local = bots.filter { canonical($0.machineID) == machine }
        return local.first(where: Self.isMain) ?? local.first
    }

    private static func isMain(_ bot: BotRosterItem) -> Bool {
        bot.isMain ?? CrossThreadBot.isMainID(HostScopedThreadID.rawThreadID(from: bot.id))
    }

    /// Two computers can share a name, and then it says nothing about which one is meant.
    private func canonical(_ machine: String) -> String {
        let id = machine.trimmingCharacters(in: .whitespacesAndNewlines)
        if id.isEmpty || machines.contains(where: { $0.id == id }) { return id }
        let paired = pairedID(id)
        if paired != id { return paired }
        let named = machines.filter { $0.name == id }
        return named.count == 1 ? named[0].id : id
    }
}

extension BotRosterItem {
    /// Its session thread and its open chat tabs, as the computer named them.
    var conversationIDs: [String] { [activeThreadID].compactMap { $0 } + chatThreadIDs }
}

extension WorkspaceViewModel: BotThreadRouting {
    /// Reads the latest lists without observing them.
    private var botThreadResolver: BotThreadResolver {
        BotThreadResolver(
            bots: _latestSnapshot?.bots ?? [], threads: _latestSnapshot?.threads ?? [], machines: _latestSnapshot?.machines ?? [],
            pairedID: { [client] in LiveGoatCoreClient.pairedEnvironmentID(forPushMachine: $0, client: client) },
            isStarting: _latestSnapshot == nil || didHydrateFromHotShell
        )
    }

    func botThreadResolution(of ref: GoatThreadRef) -> BotThreadResolution { botThreadResolver.resolve(ref) }

    func shows(_ route: GoatRoute, botOf conversation: BotConversation) -> Bool { botThreadResolver.shows(route, botOf: conversation) }

    /// Right after a cold start a link can name a thread before the phone knows any bot. Waits shortly for the roster. False when the person
    /// went somewhere else meanwhile, and then the link must not take them away.
    @discardableResult
    func waitForBots(of link: GoatDeepLink, atMost limit: Duration = .seconds(2)) async -> Bool {
        let place = BotsScreenLocation(navigator)
        let end = ContinuousClock.now.advanced(by: limit)
        while awaitsBots(of: link), ContinuousClock.now < end {
            do { try await Task.sleep(for: .milliseconds(50)) } catch { return true }
            guard BotsScreenLocation(navigator) == place else { return false }
        }
        return true
    }

    /// Whether the phone cannot say yet if the link's thread is a bot's conversation.
    func awaitsBots(of link: GoatDeepLink) -> Bool {
        switch link {
        case .detail(.thread(.existing(let ref))), .threadPrompt(let ref, _): botThreadResolution(of: ref) == .unknown
        default: false
        }
    }
}
