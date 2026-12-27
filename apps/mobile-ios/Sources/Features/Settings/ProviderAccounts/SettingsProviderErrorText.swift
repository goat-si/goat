import Foundation

/// RN settingsErrorCopy.ts:9-38: hide transport dumps while keeping clean host refusal messages.
enum SettingsProviderErrorText {
    static func message(_ error: any Error, fallback: String) -> String {
        if let core = error as? GoatCoreError, case .coreBindingNotAttached = core { return fallback }
        let raw = (error as? any LocalizedError)?.errorDescription?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !raw.isEmpty else { return fallback }
        let stack = "(?m)^\\s*at\\s+\\S+\\s+\\(.+:\\d+:\\d+\\)"
        let candidate = raw.range(of: stack, options: .regularExpression) == nil ? raw : String(raw.split(whereSeparator: \.isNewline).first ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !candidate.isEmpty, candidate.range(of: stack, options: .regularExpression) == nil,
              candidate.range(of: "^\\[object\\s+\\w+\\]$", options: .regularExpression) == nil else { return fallback }
        let dump = "(?:^|\\b)(?:TypeError|ReferenceError|SyntaxError|RangeError|URIError|AbortError|FetchError):|(?:JSON\\s+Parse\\s+error|Unexpected\\s+token\\s+.+\\s+in\\s+JSON|Unexpected\\s+end\\s+of\\s+JSON|ECONNREFUSED|ECONNRESET|ENOTFOUND|ETIMEDOUT|EAI_AGAIN|Network\\s+request\\s+failed|Failed\\s+to\\s+fetch|Load\\s+failed|Malformed\\s+[\\w\\s-]+\\s+response\\s+from\\s+host)|<!doctype\\s+html|<html[\\s>]"
        return candidate.range(of: dump, options: [.regularExpression, .caseInsensitive]) == nil ? candidate : fallback
    }
    static func homeMessage(_ error: any Error, fallback: String) -> String {
        if let route = error as? SettingsProviderRouteError {
            if route.code == "provider_instance_busy" { return GoatL10n.sourceText("Wait for this instance's active turns to finish before changing its model route.") }
            if route.code == "provider_instance_stale" { return GoatL10n.sourceText("Settings changed on another device. Review them and try again.") }
        }
        return message(error, fallback: fallback)
    }
}
