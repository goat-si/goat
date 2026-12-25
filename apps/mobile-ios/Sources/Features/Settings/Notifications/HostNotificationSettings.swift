import Foundation

/// Quiet-hours window (crates/goat2-contracts QuietHoursSettings). Times are 24-hour HH:MM.
public struct HostQuietHours: Equatable, Sendable {
    public var enabled: Bool
    public var start: String
    public var end: String
    public var timezone: String?

    public init(enabled: Bool, start: String, end: String, timezone: String? = nil) {
        self.enabled = enabled
        self.start = start
        self.end = end
        self.timezone = timezone
    }
}

/// Finished-turn policy (TurnCompleteNotificationMode). Raw values match the host wire names.
public enum TurnCompleteNotificationMode: String, Equatable, Sendable, CaseIterable {
    case off
    case unfocused
    case longOnly = "long_only"
    case always

    /// HostNotificationSettingsSection.tsx:129-137.
    public var label: String {
        localizedLabel()
    }

    public func localizedLabel(locale: Locale? = nil) -> String {
        switch self {
        case .off: SettingsL10n.string("notifications_turn_mode_off", en: "Off", ko: "끄기", locale: locale)
        case .unfocused: SettingsL10n.string("notifications_turn_mode_unfocused", en: "When unfocused", ko: "포커스 없을 때", locale: locale)
        case .longOnly: SettingsL10n.string("notifications_turn_mode_long_only", en: "Long runs only (1m+)", ko: "긴 작업만 (1분 이상)", locale: locale)
        case .always: SettingsL10n.string("notifications_turn_mode_always", en: "Always", ko: "항상", locale: locale)
        }
    }
}

/// Host notification settings the phone can read and, when canWrite, update.
/// Defaults match DEFAULT_HOST_NOTIFICATION_SETTINGS (packages/goat2-client notifications.ts:17-23).
public struct HostNotificationSettings: Equatable, Sendable {
    public static let quietWindows: [(start: String, end: String)] = [
        ("22:00", "08:00"), ("23:00", "07:00"), ("21:00", "07:00"), ("00:00", "08:00"),
    ]
    public static let graceSeconds = [0, 15, 30, 60]
    public static let fallbackQuiet = HostQuietHours(enabled: false, start: "22:00", end: "08:00")

    public var quietHours: HostQuietHours?
    public var turnCompleteMode: TurnCompleteNotificationMode
    public var phoneOnlyWhenAway: Bool
    public var awayAfterSecs: Int
    public var heldEscalationSecs: Int
    public var muteExemptNeedsYou: Bool
    /// Which agents may alert this account (goat2 #6446). Nil: the computer did not send it, which reads as all agents.
    public var agentScope: AgentNotificationScope?
    /// When `true`, redact sensitive message snippets from outbound push and desktop notifications (goat2 #6886).
    public var hidePreviews: Bool

    public init(
        quietHours: HostQuietHours? = nil,
        turnCompleteMode: TurnCompleteNotificationMode = .unfocused,
        phoneOnlyWhenAway: Bool = false,
        awayAfterSecs: Int = 60,
        heldEscalationSecs: Int = 30,
        muteExemptNeedsYou: Bool = true,
        agentScope: AgentNotificationScope? = nil,
        hidePreviews: Bool = false
    ) {
        self.agentScope = agentScope
        self.quietHours = quietHours
        self.turnCompleteMode = turnCompleteMode
        self.phoneOnlyWhenAway = phoneOnlyWhenAway
        self.awayAfterSecs = awayAfterSecs
        self.heldEscalationSecs = heldEscalationSecs
        self.muteExemptNeedsYou = muteExemptNeedsYou
        self.hidePreviews = hidePreviews
    }

    /// A missing window reads as off, 22:00-08:00 (HostNotificationSettingsSection.tsx:128).
    public var resolvedQuietHours: HostQuietHours { quietHours ?? Self.fallbackQuiet }
}

/// Host AgentNotificationScope (goat2 #6446, crates/goat2-contracts notifications.rs). Raw values are the wire names.
public enum AgentNotificationScope: String, Equatable, Sendable, CaseIterable {
    case allAgents = "all_agents"
    case ownedAgentsOnly = "owned_agents_only"
}

public struct HostNotificationSettingsSnapshot: Equatable, Sendable {
    public var settings: HostNotificationSettings
    public var canWrite: Bool

    public init(settings: HostNotificationSettings, canWrite: Bool) {
        self.settings = settings
        self.canWrite = canWrite
    }
}

public enum HostNotificationSettingsUpdate: Equatable, Sendable {
    case saved(HostNotificationSettings)
    case failed(message: String?)
}

/// Host notification get/update. Nil read means the computer did not answer, which hides the sections
/// (HostNotificationSettingsSection.tsx:98-100).
@MainActor
public protocol HostNotificationSettingsServing: AnyObject {
    func read() async -> HostNotificationSettingsSnapshot?
    func update(_ settings: HostNotificationSettings) async -> HostNotificationSettingsUpdate
}
