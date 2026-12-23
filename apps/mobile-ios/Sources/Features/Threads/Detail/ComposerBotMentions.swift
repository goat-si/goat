import SwiftUI

extension ComposerMentionSource {
    /// The bots of the thread's own computer (web `reachableBots`). A pick names the bot in the message: a link to its chat,
    /// whose sent record carries the bot's id.
    static func botCandidates(
        _ bots: [BotRosterItem], environmentID: String, excludingThreadID: String? = nil,
        registry: ComposerThreadMentionRegistry = .shared
    ) -> [ComposerTriggerCandidate] {
        let own = excludingThreadID.map { ComposerRemoteThreadIDParser.parse($0).rawThreadID }
        return bots.compactMap { item in
            guard item.machineID == environmentID, let session = item.activeThreadID.map({ ComposerRemoteThreadIDParser.parse($0).rawThreadID }),
                  !session.isEmpty, session != own, own.map(item.chatThreadIDs.contains) != true else { return nil }
            let bot = CrossThreadBot(item)
            registry.register(bot: bot, rawThreadID: session)
            let label = bot.name.replacingOccurrences(of: "[", with: "(").replacingOccurrences(of: "]", with: ")")
                .replacingOccurrences(of: "`", with: "'")
            var candidate = ComposerTriggerCandidate(
                id: "bot:\(item.machineID)::\(bot.botID)", kind: .bot, title: bot.name, subtitle: CrossThreadText.trimmed(item.roleSummary),
                symbol: "", aliases: [formatGoatBotAtHandle(name: bot.name, fallbackID: bot.botID)] + KoreanAddressParticle.forms(of: bot.name),
                action: .insert("[\(label)](goat-thread://v1/\(session))")
            )
            candidate.bot = bot
            return candidate
        }
    }
}

/// The particles that say who a message is for: 에게, 한테 and 께, also with 만, 도 or 는. 에게서 and 한테서 say who something came
/// from, so they are not among them.
enum KoreanAddressParticle {
    static let all = ["에게", "한테", "께"].flatMap { base in ["만", "도", "는", ""].map { base + $0 } } + ["에겐", "한텐"]

    /// `GOAT` of `GOAT에게`, or nil when no particle ends the text or nothing stands before it.
    static func stripped(from text: String) -> String? {
        let text = text.precomposedStringWithCanonicalMapping
        guard let particle = all.filter({ text.hasSuffix($0) }).max(by: { $0.count < $1.count }), particle.count < text.count else { return nil }
        return String(text.dropLast(particle.count))
    }

    /// The particle typed after one of a bot's names, which stays behind the name a pick puts there.
    static func typed(in query: String, after names: [String]) -> String {
        guard let name = stripped(from: query) else { return "" }
        func key(_ text: String) -> String { text.precomposedStringWithCanonicalMapping.lowercased() }
        guard !names.contains(where: { key($0) == key(query) }), names.contains(where: { key($0) == key(name) }) else { return "" }
        return String(query.precomposedStringWithCanonicalMapping.dropFirst(name.count))
    }

    static func forms(of name: String) -> [String] { ["에게", "한테", "께"].map { name + $0 } }
}

/// Loads the picture of a bot whose face is one.
private struct CrossThreadBotAvatarKey: EnvironmentKey {
    static let defaultValue: BotAvatarImageLoader? = nil
}

extension EnvironmentValues {
    var crossThreadBotAvatar: BotAvatarImageLoader? {
        get { self[CrossThreadBotAvatarKey.self] }
        set { self[CrossThreadBotAvatarKey.self] = newValue }
    }
}
