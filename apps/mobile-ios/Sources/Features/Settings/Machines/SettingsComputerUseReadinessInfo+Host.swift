import Foundation

extension SettingsComputerUseReadinessInfo {
    /// Reads the computer's answer to computer_use_permissions. The next step is the computer's own sentence.
    init(permissions: [String: Any], locale: Locale? = nil) {
        func word(_ key: String) -> String? {
            (permissions[key] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        func grant(_ key: String) -> String? {
            permissions[key] as? String ?? (permissions[key + "Granted"] as? Bool).map { $0 ? "granted" : "denied" }
        }
        func shown(_ grant: String) -> String { grant == "denied" ? GoatL10n.sourceText("denied", locale: locale) : grant }

        let enabled = (permissions["enabled"] as? Bool) ?? (permissions["computerUseEnabled"] as? Bool) ?? true
        let state = word("state")?.lowercased(), driver = word("driverState")?.lowercased()
        var steps: [String] = []
        if let next = word("nextStep"), !next.isEmpty { steps.append(next) }
        if let recording = grant("screenRecording"), recording.lowercased() != "granted" {
            let status = shown(recording)
            steps.append(GoatL10n.sourceText("Screen Recording: \(status)", ko: "화면 기록: \(status)", locale: locale))
        }
        if let accessibility = grant("accessibility"), accessibility.lowercased() != "granted" {
            let status = shown(accessibility)
            steps.append(GoatL10n.sourceText("Accessibility: \(status)", ko: "손쉬운 사용: \(status)", locale: locale))
        }
        if driver == "not_installed" {
            steps.append(GoatL10n.sourceText("Install the Computer Use driver on GOAT desktop.", locale: locale))
        } else if driver == "missing" {
            steps.append(GoatL10n.sourceText("Computer Use driver is unavailable on this computer.", locale: locale))
        }
        self.init(summary: Self.summary(enabled: enabled, state: state, driver: driver, isReady: steps.isEmpty, locale), steps: steps)
    }

    private static func summary(enabled: Bool, state: String?, driver: String?, isReady: Bool, _ locale: Locale?) -> String {
        guard enabled else { return GoatL10n.sourceText("Computer Use is turned off on this computer.", locale: locale) }
        if let state, state != "ready" {
            return switch state {
            case "driver_unavailable": GoatL10n.sourceText("Computer Use driver is unavailable on this computer.", locale: locale)
            case "helper_unreachable": GoatL10n.sourceText("Computer Use helper is unreachable on this computer.", locale: locale)
            case "identity_unverified":
                GoatL10n.sourceText("Computer Use helper signing identity could not be verified.", locale: locale)
            case "permission_missing": GoatL10n.sourceText("Computer Use needs permissions on this computer.", locale: locale)
            default: GoatL10n.sourceText("Computer Use is not ready on this computer.", locale: locale)
            }
        }
        if driver == "missing" || driver == "not_installed" {
            return GoatL10n.sourceText("Computer Use driver is not ready on this computer.", locale: locale)
        }
        return isReady
            ? GoatL10n.sourceText("Computer Use is ready on this computer.", locale: locale)
            : GoatL10n.sourceText("Computer Use needs permissions on this computer.", locale: locale)
    }
}
