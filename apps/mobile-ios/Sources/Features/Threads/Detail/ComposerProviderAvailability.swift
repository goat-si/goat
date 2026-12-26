import Foundation

/// Why a provider's models cannot run (RN lib/modelOptions.ts:329-334, which leaves them out).
enum ComposerProviderAvailability: Equatable {
    case ready, notInstalled, signedOut, unavailable

    /// Reads one entry of the host's providers frame. An older host that says nothing about it counts as ready.
    init(entry: [String: Any]) {
        let probe = entry["probe"] as? [String: Any]
        let auth = (probe?["auth"] as? [String: Any]) ?? (entry["auth"] as? [String: Any])
        if (probe?["installed"] as? Bool) ?? (entry["installed"] as? Bool) == false {
            self = .notInstalled
        } else if auth?["status"] as? String == "unauthenticated" {
            self = .signedOut
        } else if entry["driver"] as? String == "antigravity", entry["availability"] as? String == "unavailable" {
            self = .unavailable
        } else {
            self = .ready
        }
    }

    /// The model row's second line.
    func note(provider: String, locale: Locale) -> String? {
        switch self {
        case .ready: return nil
        case .notInstalled: return GoatL10n.sourceText("\(provider) is not installed on the computer", locale: locale)
        case .signedOut: return GoatL10n.sourceText("Sign in to \(provider) on the computer", locale: locale)
        case .unavailable: return GoatL10n.sourceText("\(provider) is unavailable on the computer", locale: locale)
        }
    }
}
