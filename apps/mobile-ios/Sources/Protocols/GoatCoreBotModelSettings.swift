import Foundation

public enum SettingsBotOptionValue: Equatable, Sendable {
    case text(String)
    case boolean(Bool)
}
public struct SettingsBotModelOption: Equatable, Sendable {
    public let id: String
    public let value: SettingsBotOptionValue
    public init(id: String, value: SettingsBotOptionValue) { self.id = id; self.value = value }
}

// RN: SettingsGoatBotRouteScreen.tsx:679-825; MobileBackupModelsSection.tsx:28-58.
public struct SettingsBotModelChoice: Identifiable, Equatable, Sendable {
    public let instanceID: String
    public let model: String
    public let label: String
    public let providerLabel: String
    public let options: [SettingsBotModelOption]
    public var id: String { "\(instanceID)::\(model)" }
    public init(instanceID: String, model: String, label: String, providerLabel: String, options: [SettingsBotModelOption] = []) {
        self.instanceID = instanceID; self.model = model; self.label = label; self.providerLabel = providerLabel; self.options = options
    }
    public func sameSelection(as other: Self) -> Bool {
        instanceID == other.instanceID && model == other.model &&
            options.sorted(by: { $0.id < $1.id }) == other.options.sorted(by: { $0.id < $1.id })
    }
}

public struct SettingsBotFallbackConsent: Equatable, Sendable {
    public let fromProvider: String
    public let selection: SettingsBotModelChoice
    public let consentedAt: Date
    public let scope: String
    public init(fromProvider: String, selection: SettingsBotModelChoice, consentedAt: Date, scope: String) {
        self.fromProvider = fromProvider; self.selection = selection; self.consentedAt = consentedAt; self.scope = scope
    }
}

public struct SettingsBotFallback: Equatable, Sendable {
    public let selection: SettingsBotModelChoice
    public let consent: SettingsBotFallbackConsent?
    public init(selection: SettingsBotModelChoice, consent: SettingsBotFallbackConsent? = nil) {
        self.selection = selection; self.consent = consent
    }
}

public enum SettingsBotRoutingUpdate: Equatable, Sendable {
    case sessionRouting(String)
    case autoPlacement(Bool)
}

public struct SettingsBotModelsSnapshot: Equatable, Sendable {
    public let environmentID: String
    public let botID: String
    public let connected: Bool
    public let writable: Bool
    public let selected: SettingsBotModelChoice
    public let choices: [SettingsBotModelChoice]
    public let backupsSupported: Bool
    public let fallbacks: [SettingsBotFallback]
    public let sessionRouting: String?
    public let autoPlacement: Bool?
    public let settingsWritable: Bool
    public init(environmentID: String, botID: String, connected: Bool, writable: Bool,
                selected: SettingsBotModelChoice, choices: [SettingsBotModelChoice],
                backupsSupported: Bool, fallbacks: [SettingsBotFallback], sessionRouting: String? = nil,
                autoPlacement: Bool? = nil, settingsWritable: Bool = false) {
        self.environmentID = environmentID; self.botID = botID; self.connected = connected; self.writable = writable
        self.selected = selected; self.choices = choices; self.backupsSupported = backupsSupported; self.fallbacks = fallbacks
        self.sessionRouting = sessionRouting; self.autoPlacement = autoPlacement; self.settingsWritable = settingsWritable
    }
}
