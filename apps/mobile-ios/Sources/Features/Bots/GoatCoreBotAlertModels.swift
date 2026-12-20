import Foundation

// RN: packages/client-runtime/src/goatBot/attention.ts:26-30.
public enum SettingsBotAlertChoice: String, CaseIterable, Sendable {
    case needsYou = "needs_you"
    case needsYouAndResults = "needs_you_and_results"
    case off

    var label: String {
        switch self {
        case .needsYou: "Needs you"
        case .needsYouAndResults: "Needs you and results"
        case .off: "Off"
        }
    }
}

// RN: SettingsGoatBotRouteScreen.tsx:221-268.
public struct SettingsBotAlertComputer: Identifiable, Equatable, Sendable {
    public let id: String
    public let label: String
    public let connected: Bool
    public let supportsAttention: Bool
    public let writable: Bool
    public var alerts: SettingsBotAlertChoice

    public init(id: String, label: String, connected: Bool, supportsAttention: Bool,
                writable: Bool, alerts: SettingsBotAlertChoice) {
        self.id = id; self.label = label; self.connected = connected
        self.supportsAttention = supportsAttention; self.writable = writable; self.alerts = alerts
    }
}
