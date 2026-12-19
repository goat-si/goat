import Foundation

/// How the shell presents a Settings route (mirrors the shell lane's `GoatRoutePresentation`).
public enum SettingsRoutePresentation: Equatable, Sendable {
    case card
    case formSheet(detents: [Double], grabberVisible: Bool)
    case fullScreenModal
}

/// Who builds the screen behind a route.
public enum SettingsRouteOwner: Equatable, Sendable {
    /// The Settings list itself.
    case hub
    /// A Settings page this lane builds (PR2).
    case page
    /// The Usage screen (PR3).
    case usage
    /// Another lane's screen: Decision inbox (lane 12E), Add Environment (pairing lane).
    case external
    /// RN hides it for GOAT 2 hosts (SettingsRouteScreen.logic.ts:84-89); kept so links still resolve.
    case unreachableOnGoat2
}

/// RN route names for Settings, from Stack.tsx `SETTINGS_SCREENS` and goat-settings-screens.ts. The shell maps each
/// to its `GoatRoute` in one line.
public enum SettingsRouteName: String, CaseIterable, Sendable, Hashable {
    case settings = "Settings"
    case settingsAccount = "SettingsAccount"
    case settingsAccountDelete = "SettingsAccountDelete"
    case settingsEnvironments = "SettingsEnvironments"
    case settingsEnvironmentDetail = "SettingsEnvironmentDetail"
    case settingsEnvironmentNew = "SettingsEnvironmentNew"
    case settingsHubNodes = "SettingsHubNodes"
    case settingsNotifications = "SettingsNotifications"
    case settingsAppearance = "SettingsAppearance"
    case settingsLanguage = "SettingsLanguage"
    case settingsNavigation = "SettingsNavigation"
    case settingsKeyboard = "SettingsKeyboard"
    case settingsMicrophone = "SettingsMicrophone"
    case settingsGoatBot = "SettingsGoatBot"
    case settingsChannels = "SettingsChannels"
    case settingsConnectors = "SettingsConnectors"
    case settingsDecisionInbox = "SettingsDecisionInbox"
    case settingsScheduledTasks = "SettingsScheduledTasks"
    case settingsScheduledTaskNew = "SettingsScheduledTaskNew"
    case settingsScheduledTaskEdit = "SettingsScheduledTaskEdit"
    case settingsScheduledTaskModel = "SettingsScheduledTaskModel"
    case settingsProjectOverview = "SettingsProjectOverview"
    case settingsOrganization = "SettingsOrganization"
    case settingsProjectGrouping = "SettingsProjectGrouping"
    case settingsThreads = "SettingsThreads"
    case settingsFollowUp = "SettingsFollowUp"
    case settingsArchive = "SettingsArchive"
    case settingsMemory = "SettingsMemory"
    case settingsProviderAccounts = "SettingsProviderAccounts"
    case settingsEnvironmentNewThreads = "SettingsEnvironmentNewThreads"
    case settingsEnvironmentSourceControl = "SettingsEnvironmentSourceControl"
    case settingsEnvironmentAgentBehavior = "SettingsEnvironmentAgentBehavior"
    case settingsEnvironmentMaintenance = "SettingsEnvironmentMaintenance"
    case settingsAbout = "SettingsAbout"
    case settingsClientStorage = "SettingsClientStorage"
    case settingsDiagnostics = "SettingsDiagnostics"
    case settingsOpenSourceLicenses = "SettingsOpenSourceLicenses"
    case settingsOpenSourceLicense = "SettingsOpenSourceLicense"
    case settingsLegal = "SettingsLegal"
    case settingsUsage = "SettingsUsage"
    case settingsUsageAccount = "SettingsUsageAccount"

    /// Header title. Where the RN screen sets its own title it wins over the Stack option
    /// (SettingsEnvironments shows "Machines", SettingsEnvironmentsRouteScreen.tsx:292).
    public var title: String {
        switch self {
        case .settings: "Settings"
        case .settingsAccount: "Account"
        case .settingsAccountDelete: "Delete account"
        case .settingsEnvironments: "Machines"
        case .settingsEnvironmentDetail: "Environment"
        case .settingsEnvironmentNew: "Add Environment"
        case .settingsHubNodes: "Hub devices"
        case .settingsNotifications: "Notifications"
        case .settingsAppearance: "Appearance"
        case .settingsLanguage: "Language"
        case .settingsNavigation: "Navigation tabs"
        case .settingsKeyboard: "Keyboard"
        case .settingsMicrophone: "Microphone"
        case .settingsGoatBot: "GOAT Bot"
        case .settingsChannels: "Channels"
        case .settingsConnectors: "Connectors"
        case .settingsDecisionInbox: "Decision inbox"
        case .settingsScheduledTasks: "Scheduled Tasks"
        case .settingsScheduledTaskNew: "New scheduled task"
        case .settingsScheduledTaskEdit: "Edit scheduled task"
        case .settingsScheduledTaskModel: ""
        case .settingsProjectOverview: "Project overview"
        case .settingsOrganization, .settingsProjectGrouping: "Project grouping"
        case .settingsThreads: "Thread behavior"
        case .settingsFollowUp: "Follow-ups"
        case .settingsArchive: "Archived threads"
        case .settingsMemory: "Memory"
        case .settingsProviderAccounts: "Provider accounts"
        case .settingsEnvironmentNewThreads: "New threads"
        case .settingsEnvironmentSourceControl: "Source control"
        case .settingsEnvironmentAgentBehavior: "Agent behavior"
        case .settingsEnvironmentMaintenance: "Maintenance"
        case .settingsAbout: "About GOAT 2"
        case .settingsClientStorage: "Storage on this device"
        case .settingsDiagnostics: "Diagnostics"
        case .settingsOpenSourceLicenses: "Open source licenses"
        case .settingsOpenSourceLicense: "License notice"
        case .settingsLegal: "Legal"
        case .settingsUsage: "Usage"
        case .settingsUsageAccount: "Account"
        }
    }

    /// RN linking path; nil where RN has none.
    public var linkingPath: String? {
        switch self {
        case .settings: "settings"
        case .settingsAccount: "settings/account"
        case .settingsAccountDelete: "settings/account/delete"
        case .settingsEnvironments: "settings/environments"
        case .settingsEnvironmentDetail: "settings/environments/:environmentId"
        case .settingsEnvironmentNew: "settings/environment-new"
        case .settingsHubNodes: "settings/hub-devices"
        case .settingsNotifications: "settings/notifications"
        case .settingsAppearance: "settings/appearance"
        case .settingsLanguage: "settings/language"
        case .settingsNavigation: "settings/navigation-tabs"
        case .settingsKeyboard: "settings/keyboard"
        case .settingsMicrophone: "settings/microphone"
        case .settingsGoatBot: "settings/goat-bot"
        case .settingsChannels: "settings/channels"
        case .settingsConnectors: "settings/connectors"
        case .settingsDecisionInbox: "settings/decision-inbox"
        case .settingsScheduledTasks: "settings/scheduled-tasks"
        case .settingsScheduledTaskNew: "settings/scheduled-tasks/new"
        case .settingsScheduledTaskEdit, .settingsScheduledTaskModel, .settingsUsageAccount: nil
        case .settingsProjectOverview: "settings/project"
        case .settingsOrganization: "settings/organization"
        case .settingsProjectGrouping: "settings/project-grouping"
        case .settingsThreads: "settings/thread-preferences"
        case .settingsFollowUp: "settings/follow-ups"
        case .settingsArchive: "settings/archive"
        case .settingsMemory: "settings/memory"
        case .settingsProviderAccounts: "settings/provider-accounts"
        case .settingsEnvironmentNewThreads: "settings/new-threads"
        case .settingsEnvironmentSourceControl: "settings/source-control"
        case .settingsEnvironmentAgentBehavior: "settings/agent-behavior"
        case .settingsEnvironmentMaintenance: "settings/maintenance"
        case .settingsAbout: "settings/about"
        case .settingsClientStorage: "settings/client-storage"
        case .settingsDiagnostics: "settings/diagnostics"
        case .settingsOpenSourceLicenses: "settings/open-source-licenses"
        case .settingsOpenSourceLicense: "settings/open-source-licenses/:entryKey"
        case .settingsLegal: "settings/legal"
        case .settingsUsage: "settings/usage"
        }
    }

    /// Legal is a full-screen modal (Stack.tsx:249-254); the scheduled-task model picker is a form sheet with
    /// detent [1] and a grabber (Stack.tsx:259-262); every other Settings screen is a pushed card.
    public var presentation: SettingsRoutePresentation {
        switch self {
        case .settingsLegal: .fullScreenModal
        case .settingsScheduledTaskModel: .formSheet(detents: [1], grabberVisible: true)
        default: .card
        }
    }

    public var owner: SettingsRouteOwner {
        switch self {
        case .settings: .hub
        case .settingsUsage, .settingsUsageAccount: .usage
        case .settingsDecisionInbox, .settingsEnvironmentNew: .external
        case .settingsHubNodes, .settingsScheduledTaskModel, .settingsProviderAccounts,
             .settingsEnvironmentNewThreads, .settingsEnvironmentSourceControl, .settingsEnvironmentAgentBehavior,
             .settingsEnvironmentMaintenance:
            .unreachableOnGoat2
        default: .page
        }
    }
}

/// One navigation request leaving a Settings view: the RN route name plus its params.
public struct SettingsRouteRequest: Equatable, Hashable, Sendable {
    public let name: SettingsRouteName
    public let params: [String: String]

    public init(_ name: SettingsRouteName, params: [String: String] = [:]) {
        self.name = name
        self.params = params
    }
}
