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
    case settingsAgentApprovals = "SettingsAgentApprovals"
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
    /// Native only: the 1Password accounts of one machine.
    case settingsSecretProviders = "SettingsSecretProviders"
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

    /// Header title resolved for `locale` (defaulting to `GoatL10n.activeLocale`).
    /// Where the RN screen sets its own title it wins over the Stack option
    /// (SettingsEnvironments shows "Machines", SettingsEnvironmentsRouteScreen.tsx:292).
    public var title: String {
        localizedTitle()
    }

    public func localizedTitle(locale: Locale? = nil) -> String {
        let effectiveLocale = locale ?? GoatL10n.activeLocale
        func l10n(_ key: GoatL10nKey) -> String { GoatL10n.string(key, locale: effectiveLocale) }
        switch self {
        case .settings: return l10n(.settingsTitle)
        case .settingsAccount: return l10n(.settingsAccount)
        case .settingsAccountDelete: return GoatL10n.sourceText("Delete account", locale: effectiveLocale)
        case .settingsEnvironments: return l10n(.machinesTitle)
        case .settingsEnvironmentDetail: return GoatL10n.sourceText("Environment", locale: effectiveLocale)
        case .settingsEnvironmentNew: return GoatL10n.sourceText("Add Environment", locale: effectiveLocale)
        case .settingsHubNodes: return GoatL10n.sourceText("Hub devices", locale: effectiveLocale)
        case .settingsNotifications: return l10n(.notificationsTitle)
        case .settingsAppearance: return l10n(.settingsAppearance)
        case .settingsLanguage: return l10n(.settingsLanguage)
        case .settingsNavigation: return GoatL10n.sourceText("Navigation tabs", locale: effectiveLocale)
        case .settingsKeyboard: return GoatL10n.sourceText("Keyboard", locale: effectiveLocale)
        case .settingsMicrophone: return GoatL10n.sourceText("Microphone", locale: effectiveLocale)
        case .settingsGoatBot: return "GOAT Bot"
        case .settingsChannels: return GoatL10n.sourceText("Channels", locale: effectiveLocale)
        case .settingsConnectors: return GoatL10n.sourceText("Connectors", locale: effectiveLocale)
        case .settingsAgentApprovals: return GoatL10n.sourceText("Agent approvals", ko: "에이전트 승인", locale: effectiveLocale)
        case .settingsDecisionInbox: return GoatL10n.sourceText("Decision inbox", locale: effectiveLocale)
        case .settingsScheduledTasks: return GoatSupportedLocale.resolve(from: effectiveLocale) == .en ? "Scheduled Tasks" : l10n(.fleetScheduledTasks)
        case .settingsScheduledTaskNew: return GoatL10n.sourceText("New scheduled task", locale: effectiveLocale)
        case .settingsScheduledTaskEdit: return GoatL10n.sourceText("Edit scheduled task", locale: effectiveLocale)
        case .settingsScheduledTaskModel: return ""
        case .settingsProjectOverview: return GoatL10n.sourceText("Project overview", locale: effectiveLocale)
        case .settingsOrganization, .settingsProjectGrouping: return GoatL10n.sourceText("Project grouping", locale: effectiveLocale)
        case .settingsThreads: return GoatL10n.sourceText("Thread behavior", locale: effectiveLocale)
        case .settingsFollowUp: return GoatL10n.sourceText("Follow-ups", locale: effectiveLocale)
        case .settingsArchive: return l10n(.threadsArchivedTitle)
        case .settingsMemory: return l10n(.memoryTitle)
        case .settingsProviderAccounts: return GoatL10n.sourceText("Provider accounts", locale: effectiveLocale)
        case .settingsSecretProviders: return GoatL10n.sourceText("1Password accounts", locale: effectiveLocale)
        case .settingsEnvironmentNewThreads: return GoatL10n.sourceText("New threads", locale: effectiveLocale)
        case .settingsEnvironmentSourceControl: return GoatL10n.sourceText("Source control", locale: effectiveLocale)
        case .settingsEnvironmentAgentBehavior: return GoatL10n.sourceText("Agent behavior", locale: effectiveLocale)
        case .settingsEnvironmentMaintenance: return GoatL10n.sourceText("Maintenance", locale: effectiveLocale)
        case .settingsAbout: return GoatL10n.sourceText("About GOAT2", locale: effectiveLocale)
        case .settingsClientStorage: return GoatL10n.sourceText("Storage on this device", locale: effectiveLocale)
        case .settingsDiagnostics: return l10n(.diagnosticsTitle)
        case .settingsOpenSourceLicenses: return GoatL10n.sourceText("Open source licenses", locale: effectiveLocale)
        case .settingsOpenSourceLicense: return GoatL10n.sourceText("License notice", locale: effectiveLocale)
        case .settingsLegal: return GoatL10n.sourceText("Legal", locale: effectiveLocale)
        case .settingsUsage: return l10n(.usageTitle)
        case .settingsUsageAccount: return l10n(.settingsAccount)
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
        case .settingsAgentApprovals: "settings/agent-approvals"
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
        case .settingsSecretProviders: "settings/secret-providers"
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
        case .settingsHubNodes, .settingsScheduledTaskModel,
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
