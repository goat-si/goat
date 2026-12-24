import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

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
                symbol: "", aliases: [], action: .insert("[\(label)](goat-thread://v1/\(session))")
            )
            candidate.bot = bot
            return candidate
        }
    }
}

/// The Korean particles that say who a message is for. The shared core knows them (`korean_address`).
enum KoreanAddressParticle {
    /// The particle typed after one of a bot's names, which stays behind the name a pick puts there.
    static func typed(in query: String, after names: [String]) -> String {
        guard let address = koreanAddress(text: query) else { return "" }
        func key(_ text: String) -> String { text.precomposedStringWithCanonicalMapping.lowercased() }
        guard !names.contains(where: { key($0) == key(query) }), names.contains(where: { key($0) == key(address.name) }) else { return "" }
        return address.particle
    }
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
