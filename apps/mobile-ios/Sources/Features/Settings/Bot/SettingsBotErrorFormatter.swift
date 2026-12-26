import Foundation

/// Extracts and redacts host RPC rejection messages for Settings Bot models (`S1-P1-5`),
/// falling back to a concise caller-supplied message only when the error carries no host detail.
enum SettingsBotErrorFormatter {
    static func message(_ error: any Error, fallback: String) -> String {
        if case let .rpcFailure(raw) = error as? GoatCoreError {
            let redacted = SettingsChannelPresentation.redact(raw).trimmingCharacters(in: .whitespacesAndNewlines)
            if !redacted.isEmpty { return redacted }
        }
        return fallback
    }
}

/// The sentences the GOAT Bot pages and their calls keep in English. They are translated where they are drawn, so a message
/// that is already on screen follows a change of language.
enum SettingsBotSentence {
    private static let known: Set<String> = {
        let sentences: [GoatL10nSourceText] = [
            "Bot memory reset. Active sessions will start fresh without prior memory.",
            "Bot name cannot be empty.",
            "Changing GOAT Bot home requires a Pool-enabled host or GOAT on desktop.",
            "Could not load current bot profile before updating appearance.",
            "Could not read the selected photo.",
            "Couldn't apply generated image. Try again.",
            "Couldn't change bot archive status. Try again.",
            "Couldn't change bot memory. Try again.",
            "Couldn't change the bot work machine. Try again.",
            "Couldn't generate image. Try again.",
            "Couldn't load API settings. Try again.",
            "Couldn't load Proactive Bot settings. Try again.",
            "Couldn't load bot model settings. Try again.",
            "Couldn't load bot profile. Try again.",
            "Couldn't reset bot memory. Try again.",
            "Couldn't reset the session. Try again.",
            "Couldn't run the briefing. Try again.",
            "Couldn't save Proactive Bot settings. Try again.",
            "Couldn't save backup models. Try again.",
            "Couldn't save bot model. Try again.",
            "Couldn't save bot profile. Try again.",
            "Couldn't save bot settings. Try again.",
            "Couldn't unmute this source. Try again.",
            "Couldn't update the Discord token. Try again.",
            "Couldn't upload image. Try again.",
            "Enter time as HH:MM in 24-hour format (for example 08:30).",
            "GOAT Bot's model changed. Review the backup again.",
            "Generated avatar preview URL is unavailable.",
            "Image generator returned no image.",
            "Invalid connector authorization URL.",
            "No GOAT Bot profile found on this computer.",
            "No paired computer available.",
            "Permission required to archive or restore bots.",
            "Permission required to change GOAT Bot home.",
            "Permission required to change alert settings.",
            "Permission required to change bot model.",
            "Permission required to change bot routing settings.",
            "Permission required to change the bot work machine.",
            "Permission required to reset bot memory.",
            "Permission required to reset bot session.",
            "Permission required to run Proactive Bot.",
            "Permission required to save bot profile.",
            "Permission required to save proactive settings.",
            "Permission required to unmute proactive sources.",
            "Permission required to update Discord token.",
            "Permission required to update backup bot models.",
            "Permission required to update bot memory isolation.",
            "Permission required to update bot profile.",
            "Proactive run completed.",
            "Session reset. The next message starts a fresh context.",
            "System browser unavailable",
            "The action could not be completed. Try again.",
            "This backup can't be added.",
            "This bot is no longer available on that computer.",
            "This computer does not support changing GOAT Bot home.",
            "This host does not support backup bot models.",
            "This host does not support bot work machine settings.",
            "This host does not support legacy bot routing settings.",
            "Unsupported avatar image format.",
            "Up to 4 backup models.",
        ]
        return Set(sentences.map(\.template))
    }()

    /// Other words, such as the computer's own, show as they came.
    static func text(_ message: String, locale: Locale = GoatL10n.activeLocale) -> String {
        if known.contains(message) { return GoatL10n.sourceText(GoatL10nSourceText(stringLiteral: message), locale: locale) }
        let prefix = "Request failed (", suffix = ")."
        let status = message.dropFirst(prefix.count).dropLast(suffix.count)
        if message.hasPrefix(prefix), message.hasSuffix(suffix), !status.isEmpty, status.allSatisfy(\.isNumber) {
            return GoatL10n.sourceText("Request failed (\(status)).", locale: locale)
        }
        return message
    }
}

extension SettingsBotChannelsModel {
    static let browserFallback = "Couldn't open system browser."
    /// RN host_error: the computer's message with secrets redacted; a call that got no answer reads as unreachable
    /// (useMobileBotChannels.ts:290-295,388).
    static func hostMessage(_ error: any Error) -> String {
        message(error, fallback: "Couldn't reach the computer. Try again.")
    }
    static func message(_ error: any Error, fallback: String) -> String {
        SettingsBotErrorFormatter.message(error, fallback: fallback)
    }
}
