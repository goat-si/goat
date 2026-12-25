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

extension SettingsBotChannelsModel {
    static var browserFallback: String { GoatL10n.sourceText("Couldn't open system browser.") }
    /// RN host_error: the computer's message with secrets redacted; a call that got no answer reads as unreachable
    /// (useMobileBotChannels.ts:290-295,388).
    static func hostMessage(_ error: any Error) -> String {
        message(error, fallback: GoatL10n.sourceText("Couldn't reach the computer. Try again."))
    }
    static func message(_ error: any Error, fallback: String) -> String {
        SettingsBotErrorFormatter.message(error, fallback: fallback)
    }
}
