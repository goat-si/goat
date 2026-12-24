import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Who a hand-typed message is written to. The shared core reads it (`read_typed_bot_address`).
public enum GoatBotTypedAddress: Sendable, Equatable {
    case none
    case bot(target: GoatBotComposerTarget, text: String)
    case unknown(handle: String)
    /// Several bots have this name. Sending is refused, because the wrong one would read the message.
    case ambiguous(handle: String)
}

private extension GoatBotTriggerBot {
    var addressable: FfiAddressableBot { FfiAddressableBot(botId: botID, name: name) }
}

/// Whether a typed handle, also with a Korean particle after it, names one of the bots.
func isGoatBotNamed(_ handle: String, in bots: [GoatBotTriggerBot]) -> Bool {
    findAddressedBot(handle: handle, bots: bots.map(\.addressable)) != nil
}

/// A session command acts on one bot's session. Addressed to another bot it would reach it as words.
func isGoatBotSessionCommand(_ text: String) -> Bool {
    ["/clear", "/compact"].contains(text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
}

/// Reads a hand-typed leading `@name` at Send. A machine's name is left in the message.
public func readTypedBotAddress(
    text: String,
    bots: [GoatBotTriggerBot],
    currentBotID: String,
    machines: [GoatBotTriggerMachine] = []
) -> GoatBotTypedAddress {
    switch readTypedBotAddress(
        text: text, bots: bots.map(\.addressable), currentBotId: currentBotID, otherNames: machines.map(\.label)
    ) {
    case .stayInChat: .none
    case .bot(let botID, let name, let text): .bot(target: GoatBotComposerTarget(botID: botID, name: name), text: text)
    case .unknown(let handle): .unknown(handle: handle)
    case .ambiguous(let handle): .ambiguous(handle: handle)
    }
}

extension BotL10n {
    static func severalBots(named handle: String, _ l: Locale) -> String {
        text(
            l,
            en: "More than one bot is named \(handle). Pick one from the @ list.",
            de: "Mehrere Bots heißen \(handle). Wähle einen aus der @-Liste.",
            es: "Hay varios bots que se llaman \(handle). Elige uno en la lista @.",
            fr: "Plusieurs bots s’appellent \(handle). Choisissez-en un dans la liste @.",
            ja: "\(handle)という名前のボットが複数あります。@ の一覧から選んでください。",
            ko: "\(handle)(이)라는 봇이 여러 개 있어요. @ 목록에서 선택해 주세요.",
            ptBR: "Há mais de um bot chamado \(handle). Escolha um na lista @.",
            ru: "Есть несколько ботов с именем \(handle). Выберите из списка @.",
            zh: "有多个名为 \(handle) 的机器人。请从 @ 列表中选择。"
        )
    }
}
