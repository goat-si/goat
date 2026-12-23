import Foundation

/// Result of parsing a hand-typed leading `@handle` at Send (RN `readTypedBotAddress`).
public enum GoatBotTypedAddress: Sendable, Equatable {
    case none
    case bot(target: GoatBotComposerTarget, text: String)
    case unknown(handle: String)
}

private func botMentionKey(_ value: String) -> String {
    let nfc = value.precomposedStringWithCanonicalMapping.trimmingCharacters(in: .whitespacesAndNewlines)
    return String(nfc.drop(while: { $0 == "@" })).lowercased()
}

private func botAnswersTo(_ bot: GoatBotTriggerBot, key: String) -> Bool {
    let rawID = HostScopedThreadID.rawThreadID(from: bot.botID)
    return botMentionKey(formatGoatBotAtHandle(name: bot.name, fallbackID: rawID)) == key
        || botMentionKey(bot.name) == key
        || botMentionKey(bot.botID) == key
        || botMentionKey(rawID) == key
}

/// The bot a typed handle names. A bot's own name wins; only then does a Korean particle after the name come off
/// (`@GOAT에게`, `@GOAT한테`).
func botNamed(_ handle: String, in bots: [GoatBotTriggerBot]) -> GoatBotTriggerBot? {
    let key = botMentionKey(handle)
    if let bot = bots.first(where: { botAnswersTo($0, key: key) }) { return bot }
    guard let name = KoreanAddressParticle.stripped(from: key) else { return nil }
    return bots.first { botAnswersTo($0, key: name) }
}

/// A session command acts on one bot's session. Addressed to another bot it would reach it as words.
func isGoatBotSessionCommand(_ text: String) -> Bool {
    ["/clear", "/compact"].contains(text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
}

private let leadingBotHandleRegex: NSRegularExpression? = try? NSRegularExpression(
    pattern: #"^@([\p{L}\p{N}_-]+)(?=[\s,:]|$)"#
)

/// Parses a hand-typed leading `@handle` at Send (RN `readTypedBotAddress`, `goatBotComposerTarget.ts:36-57`).
public func readTypedBotAddress(
    text: String,
    bots: [GoatBotTriggerBot],
    currentBotID: String,
    machines: [GoatBotTriggerMachine] = []
) -> GoatBotTypedAddress {
    let trimmed = String(text.drop(while: \.isWhitespace))
    guard let regex = leadingBotHandleRegex else { return .none }
    let ns = trimmed as NSString
    guard let match = regex.firstMatch(in: trimmed, range: NSRange(location: 0, length: ns.length)),
          match.numberOfRanges > 1 else {
        return .none
    }
    let handle = ns.substring(with: match.range(at: 1))
    let key = botMentionKey(handle)
    let currentRaw = HostScopedThreadID.rawThreadID(from: currentBotID)
    if let bot = botNamed(handle, in: bots) {
        if bot.botID == currentBotID || HostScopedThreadID.rawThreadID(from: bot.botID) == currentRaw {
            return .none
        }
        let afterMatch = ns.substring(from: match.range.location + match.range.length)
        let rest = String(afterMatch.drop(while: { $0.isWhitespace || $0 == "," || $0 == ":" }))
        let name = bot.name.trimmingCharacters(in: .whitespacesAndNewlines)
        return .bot(target: GoatBotComposerTarget(botID: bot.botID, name: name.isEmpty ? bot.botID : name), text: rest)
    }
    if machines.contains(where: {
        botMentionKey($0.label.trimmingCharacters(in: .whitespacesAndNewlines).split(whereSeparator: \.isWhitespace).joined(separator: "-")) == key
    }) {
        return .none
    }
    return .unknown(handle: "@\(handle)")
}
