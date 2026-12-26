import Foundation

/// `host_status.lanConnections`: how other devices may reach this computer directly
/// (`crates/goat2-contracts/src/settings.rs` LanConnectionsStatus, `packages/goat2-client/src/directMode.ts`).
struct HostLanConnections: Sendable, Equatable {
    var setting: Bool?
    var modeRaw: String?
    var leased = false
    var reason: String?
    var relayOnly = false
    var direct: String?
    var directError: String?

    init?(hostStatus: [String: Any]) {
        guard let raw = hostStatus["lanConnections"] as? [String: Any], raw["enabled"] is Bool else { return nil }
        setting = raw["setting"] as? Bool
        modeRaw = raw["mode"] as? String
        leased = raw["leased"] as? Bool ?? false
        reason = raw["reason"] as? String
        relayOnly = raw["relayOnly"] as? Bool ?? false
        direct = raw["direct"] as? String
        directError = raw["directError"] as? String
    }

    /// Nil while the person has not decided, or for a mode this app does not know.
    var mode: SettingsDirectMode? {
        if relayOnly { return modeRaw == "tailnet" ? .tailnet : .off }
        switch modeRaw {
        case "off": return .off
        case "tailnet": return .tailnet
        case "lan": return .lanAndTailnet
        case nil: return setting.map { $0 ? .lanAndTailnet : .off }
        default: return nil
        }
    }

    private var listeningAddress: String? {
        guard let value = direct?.trimmingCharacters(in: .whitespacesAndNewlines), !["", "off", "failed"].contains(value) else { return nil }
        return value
    }

    func notes(machine: String, locale: Locale? = nil) -> [String] {
        guard let mode else { return [] }
        func pair(_ en: GoatL10nSourceText, _ ko: String) -> String { GoatL10n.sourceText(en, ko: ko, locale: locale) }
        var notes: [String] = []
        if relayOnly { notes.append(pair("Windows is relay only.", "Windows는 릴레이만 사용합니다.")) }
        if !relayOnly, mode != .off, reason == "relayless" {
            notes.append(pair("No relay can reach this computer, so other machines and phones reach it directly.",
                              "이 컴퓨터에 닿는 릴레이가 없어 다른 기기와 휴대폰이 직접 연결합니다."))
        }
        if !relayOnly, mode != .lanAndTailnet, leased {
            notes.append(pair("Open while Add a machine is open on \(machine).", "\(machine)에서 기기 추가 창이 열려 있는 동안 연결을 받습니다."))
        }
        guard !relayOnly || mode == .tailnet else { return notes }
        if direct == "failed" {
            let detail = directError ?? ""
            notes.append(pair("The direct listener failed: \(detail)", "직접 연결을 열지 못했습니다: \(detail)"))
        } else if let listeningAddress, mode != .off || leased {
            notes.append(pair("Listening on \(listeningAddress)", "\(listeningAddress)에서 연결 대기 중"))
        }
        return notes
    }
}
