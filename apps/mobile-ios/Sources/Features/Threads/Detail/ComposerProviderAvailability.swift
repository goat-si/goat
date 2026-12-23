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
        let isKorean = GoatL10n.isKoreanLocale(locale)
        switch self {
        case .ready: return nil
        case .notInstalled: return isKorean ? "컴퓨터에 \(provider)이(가) 설치되어 있지 않습니다" : "\(provider) is not installed on the computer"
        case .signedOut: return isKorean ? "컴퓨터에서 \(provider)에 로그인하세요" : "Sign in to \(provider) on the computer"
        case .unavailable: return isKorean ? "컴퓨터에서 \(provider)을(를) 사용할 수 없습니다" : "\(provider) is unavailable on the computer"
        }
    }
}
