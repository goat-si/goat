import Foundation

/// The bot whose own chat a thread is, from the roster this phone already holds.
public struct CrossThreadBot: Sendable, Equatable, Hashable {
    /// The bot's id on its own machine, without the machine in front.
    public let botID: String
    public let name: String
    public let isMain: Bool
    public let face: BotFaceDescriptor?
    public let machineID: String?

    public init(botID: String, name: String, isMain: Bool, face: BotFaceDescriptor? = nil, machineID: String? = nil) {
        self.botID = botID
        self.name = name
        self.isMain = isMain
        self.face = face
        self.machineID = machineID
    }

    init(_ bot: BotRosterItem) {
        let id = HostScopedThreadID.rawThreadID(from: bot.id)
        self.init(
            botID: id, name: CrossThreadText.trimmed(bot.name) ?? id, isMain: Self.isMainID(id), face: bot.face,
            machineID: bot.machineID.isEmpty ? nil : bot.machineID
        )
    }

    static func isMainID(_ id: String) -> Bool { ["main", "bot-main", "goat"].contains(id.lowercased()) }
}

/// Which bot a thread belongs to: its session thread or one of its chat tabs. Built from the roster, so nothing is requested.
public struct CrossThreadBotIndex: Sendable {
    public static let empty = CrossThreadBotIndex(bots: [])

    private let byThread: [String: [CrossThreadBot]]

    public init(bots: [BotRosterItem]) {
        var map: [String: [CrossThreadBot]] = [:]
        for item in bots {
            let bot = CrossThreadBot(item)
            let session = item.activeThreadID.map { ComposerRemoteThreadIDParser.parse($0).rawThreadID }
            for thread in Set(item.chatThreadIDs + [session].compactMap { $0 }) where !thread.isEmpty {
                map[thread, default: []].append(bot)
            }
        }
        byThread = map
    }

    /// `machine` is an id or a name. A machine this phone does not know by that name is never taken for another one.
    func bot(
        ofThread threadID: String, machine: String?, currentEnvironmentID: String?, machines: ThreadDeliveryThreadIndex
    ) -> CrossThreadBot? {
        let parsed = ComposerRemoteThreadIDParser.parse(threadID)
        guard let held = byThread[parsed.rawThreadID] else { return nil }
        if let hint = CrossThreadText.trimmed(machine) ?? parsed.logicalEnvironmentID {
            var ids: Set<String> = [hint]
            if let id = machines.resolveMachineID(for: hint) { ids.insert(id) }
            // The host also writes a linked machine as "name (id)".
            if hint.hasSuffix(")"), let open = hint.lastIndex(of: "(") {
                ids.insert(String(hint[hint.index(after: open)...].dropLast()))
                if let id = machines.resolveMachineID(for: hint[..<open].trimmingCharacters(in: .whitespaces)) { ids.insert(id) }
            }
            return held.first { $0.machineID.map(ids.contains) == true }
        }
        return held.first { $0.machineID == currentEnvironmentID } ?? (held.count == 1 ? held[0] : nil)
    }
}

/// What a turn sent to another thread, as the host names it (the fields of `FfiTurnThreadTarget`). Shows after a reload too:
/// the stored line keeps them when the tool output is left out.
public struct CrossThreadSend: Sendable, Equatable, Hashable {
    /// The bot whose own chat the message reached, and its name when it was sent.
    public let targetBotID: String?
    public let targetBotName: String?
    /// The thread is a bot's own chat. A thread a bot only started is not one.
    public let targetIsBot: Bool
    /// The latest message the run sent there, on one line.
    public let messagePreview: String?

    /// Reads a `thread.send` result, live (`targetKind`, `targetBotId`) or stored (`threadKind`, `botId`).
    static func read(record: [String: Any], args: [String: Any]?) -> CrossThreadSend? {
        func text(_ keys: String...) -> String? { keys.lazy.compactMap { CrossThreadText.trimmed(record[$0] as? String) }.first }
        let kind = text("threadKind", "targetKind")
        // A kind that says otherwise wins over a bot id: a bot's workers carry its id too.
        let mayBeBot = kind == nil || kind == "bot"
        let id = mayBeBot ? text("botId", "targetBotId") : nil
        // The host's preview has every known secret taken out, so it goes before the call's own text.
        let said = text("messagePreview") ?? (args?["text"] as? String) ?? (args?["message"] as? String)
        let send = CrossThreadSend(
            targetBotID: id, targetBotName: mayBeBot ? text("botName", "targetBotName") : nil,
            targetIsBot: mayBeBot && (kind != nil || id != nil), messagePreview: said.flatMap(CrossThreadText.messagePreview)
        )
        return send.targetIsBot || send.messagePreview != nil ? send : nil
    }

    /// Two messages to one thread in a turn: the later one is shown.
    static func merged(_ earlier: CrossThreadSend?, _ later: CrossThreadSend?) -> CrossThreadSend? {
        guard let earlier, let later else { return earlier ?? later }
        return CrossThreadSend(
            targetBotID: earlier.targetBotID ?? later.targetBotID, targetBotName: earlier.targetBotName ?? later.targetBotName,
            targetIsBot: earlier.targetIsBot || later.targetIsBot, messagePreview: later.messagePreview ?? earlier.messagePreview
        )
    }

    /// The bot as the host named it, for one the roster does not hold.
    func namedBot(machineID: String?) -> CrossThreadBot? {
        guard targetIsBot, let id = targetBotID ?? targetBotName else { return nil }
        return CrossThreadBot(botID: id, name: targetBotName ?? id, isMain: CrossThreadBot.isMainID(id), machineID: machineID)
    }
}

enum CrossThreadText {
    static let messagePreviewLimit = 160
    static let previewLimit = 140

    static func trimmed(_ text: String?) -> String? {
        guard let text = text?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
        return text
    }

    /// `goat2_contracts::message_preview`: the whole text on one line, at most 160 characters.
    static func messagePreview(_ text: String) -> String? {
        let line = text.unicodeScalars.split { $0.properties.isWhitespace || CharacterSet.controlCharacters.contains($0) }
            .map(String.init).joined(separator: " ")
        guard !line.isEmpty else { return nil }
        guard line.unicodeScalars.count > messagePreviewLimit else { return line }
        var head = Substring(line).unicodeScalars.prefix(messagePreviewLimit - 1)
        // A joiner or space left at the cut would glue the ellipsis to half an emoji.
        while let last = head.last, last == " " || last == "\u{200D}" { head.removeLast() }
        return String(head) + "…"
    }

    /// The sender notes GOAT writes for the engine in front of another agent's message.
    private static let senderNote = try? NSRegularExpression(
        pattern: #"\A\s*\[GOAT: (?:the agent in GOAT thread "(?:[^"\\]|\\.)*"(?: on linked environment "(?:[^"\\]|\\.)*")? sent this message, not the user\.|this message came through GOAT's tools, not from the user typing in this chat\.)\]"#
    )
    private static let skillClose = "</goat_skill>"

    /// `crossThreadPreview` of the web app: the first line with words, as plain text. Empty when there is none.
    static func preview(_ text: String) -> String {
        var body = Substring(text)
        while let note = senderNote?.firstMatch(in: String(body), range: NSRange(body.startIndex..., in: body)),
              let range = Range(note.range, in: String(body)) {
            body = Substring(String(body)[range.upperBound...])
        }
        body = body.drop(while: \.isWhitespace)
        // Skill instructions stand in front of the sender's own words.
        while body.hasPrefix("<goat_skill") {
            guard let close = body.range(of: skillClose) else { return "" }
            body = body[close.upperBound...].drop(while: \.isWhitespace)
        }
        for raw in body.prefix(8000).split(whereSeparator: \.isNewline) {
            let line = raw.trimmingCharacters(in: .whitespaces)
            if line.isEmpty || line.hasPrefix("```") || line.hasPrefix("---") { continue }
            let plain = ThreadRemoteReportsParser.previewText(for: line, maxChars: 8000).trimmingCharacters(in: .whitespaces)
            guard !plain.isEmpty else { continue }
            guard plain.count > previewLimit else { return plain }
            return plain.prefix(previewLimit - 1).trimmingCharacters(in: .whitespaces) + "…"
        }
        return ""
    }
}

extension ThreadMessageItem {
    /// The report of a child thread this message is. A person can paste such a header, so only the host's and an agent's count.
    var childReport: ThreadChildWake? {
        guard inputAttribution == .agent || role == .system, body.contains(ThreadChildWakeParser.headerPrefix) else { return nil }
        return ThreadChildWakeParser.parse(body)
    }
}

/// Titles of threads that the loaded feed itself names, read in one pass: threads it started, and reports that came back.
/// A card for a thread of another machine finds its title here without asking that machine.
struct CrossThreadTitleIndex: Sendable, Equatable {
    static let empty = CrossThreadTitleIndex(entries: [])

    private var titles: [String: String] = [:]

    init(entries: [ThreadFeedSourceEntry]) {
        for entry in entries {
            switch entry {
            case .activity(let activity):
                for card in activity.turnThreadCards { add(card.title, for: card.threadID) }
                for target in activity.turnThreadTargets { add(target.title, for: target.threadID) }
            case .message(let message):
                guard let wake = message.item.childReport else { continue }
                add(wake.title, for: wake.childThreadID)
            case .item:
                continue
            }
        }
    }

    /// A later title is the newer one.
    private mutating func add(_ title: String?, for threadID: String) {
        guard let title = CrossThreadText.trimmed(title) else { return }
        titles[ComposerRemoteThreadIDParser.parse(threadID).rawThreadID] = title
    }

    func title(of threadID: String) -> String? { titles[ComposerRemoteThreadIDParser.parse(threadID).rawThreadID] }
}

extension ThreadDetailViewModel {
    /// Built when a card first needs it and kept until the feed changes.
    var feedThreadTitles: CrossThreadTitleIndex {
        guard let feed = feedDetail?.feed else { return .empty }
        let key = "\(feedUpdateGeneration):\(feed.entries.count):\(feed.entries.first?.id ?? "")"
        if let held = heldFeedTitles, held.key == key { return held.index }
        let index = CrossThreadTitleIndex(entries: feed.entries)
        heldFeedTitles = (key, index)
        return index
    }

    /// `resolveDeliveryThread`, with a title from this feed for a thread no list holds.
    var resolveNamedDeliveryThread: @MainActor @Sendable (_ threadID: String, _ machine: String?) -> ThreadDeliveryResolvedTarget? {
        { [weak self] threadID, machine in
            guard let self else { return nil }
            let found = resolveDeliveryThread?(threadID, machine)
            guard found?.title == nil, let title = feedThreadTitles.title(of: threadID) else { return found }
            var named = ThreadDeliveryResolvedTarget(
                title: title, openTargetID: found?.openTargetID ?? threadID, machineName: found?.machineName ?? machine
            )
            named.bot = found?.bot
            return named
        }
    }
}

extension ThreadFeedTurnThreadCard {
    /// The turn's record says neither what the thread is called, nor which bot it is, nor what was sent.
    var saysNothing: Bool { CrossThreadText.trimmed(title) == nil && sent == nil && CrossThreadText.trimmed(excerpt) == nil }
}

extension TurnThreadCardsExtractor {
    /// One card for one thread, once the machine around the reply is known. A result names this machine or leaves it out, and
    /// names another one by id, by name or both. A card that says nothing goes when another card or a report below shows its thread.
    static func withoutRepeats(
        _ cards: [ThreadFeedTurnThreadCard], in context: TurnThreadCardsContext, reported: Set<String>
    ) -> [ThreadFeedTurnThreadCard] {
        func raw(_ card: ThreadFeedTurnThreadCard) -> String { ComposerRemoteThreadIDParser.parse(card.threadID).rawThreadID }
        // One group for one thread, its cards in the order of the turn so that the later message is the one shown.
        var groups: [(card: ThreadFeedTurnThreadCard, members: [Int])] = []
        for (offset, next) in cards.enumerated() {
            var group = (card: next, members: [offset])
            // A merged card can know the id and the name of its machine, and so match one more.
            while let index = groups.firstIndex(where: {
                raw($0.card) == raw(group.card) && $0.card.machine(in: context).isSame(as: group.card.machine(in: context))
            }) {
                let members = (groups.remove(at: index).members + group.members).sorted()
                group = (members.dropFirst().reduce(cards[members[0]]) { merged($0, cards[$1]) }, members)
            }
            groups.insert(group, at: groups.firstIndex { $0.members[0] > group.members[0] } ?? groups.count)
        }
        let kept = groups.map(\.card)
        let told = reported.union(kept.filter { !$0.saysNothing }.map(raw))
        return kept.filter { !$0.saysNothing || !told.contains(raw($0)) }
    }

    /// The threads whose reports stand right under a reply, before the next one.
    static func threadsReported(after messageID: String, in entries: [ThreadFeedSourceEntry]) -> Set<String> {
        guard let start = entries.lastIndex(where: { $0.id == messageID }) else { return [] }
        var threads: Set<String> = []
        for case .message(let message) in entries[(start + 1)...] {
            if message.item.role == .assistant { break }
            if let report = message.item.childReport { threads.insert(ComposerRemoteThreadIDParser.parse(report.childThreadID).rawThreadID) }
        }
        return threads
    }
}
