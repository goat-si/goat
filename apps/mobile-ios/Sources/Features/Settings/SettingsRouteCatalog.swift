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
        let isKo = GoatL10n.isKoreanLocale(effectiveLocale)
        func l10n(_ key: GoatL10nKey) -> String { GoatL10n.string(key, locale: effectiveLocale) }
        switch self {
        case .settings: return l10n(.settingsTitle)
        case .settingsAccount: return l10n(.settingsAccount)
        case .settingsAccountDelete: return isKo ? "계정 삭제" : "Delete account"
        case .settingsEnvironments: return l10n(.machinesTitle)
        case .settingsEnvironmentDetail: return isKo ? "환경" : "Environment"
        case .settingsEnvironmentNew: return isKo ? "환경 추가" : "Add Environment"
        case .settingsHubNodes: return isKo ? "허브 기기" : "Hub devices"
        case .settingsNotifications: return l10n(.notificationsTitle)
        case .settingsAppearance: return l10n(.settingsAppearance)
        case .settingsLanguage: return l10n(.settingsLanguage)
        case .settingsNavigation: return isKo ? "탐색 탭" : "Navigation tabs"
        case .settingsKeyboard: return isKo ? "키보드" : "Keyboard"
        case .settingsMicrophone: return isKo ? "마이크" : "Microphone"
        case .settingsGoatBot: return "GOAT Bot"
        case .settingsChannels: return isKo ? "채널" : "Channels"
        case .settingsConnectors: return isKo ? "커넥터" : "Connectors"
        case .settingsDecisionInbox: return isKo ? "결정 요청함" : "Decision inbox"
        case .settingsScheduledTasks: return GoatSupportedLocale.resolve(from: effectiveLocale) == .en ? "Scheduled Tasks" : l10n(.fleetScheduledTasks)
        case .settingsScheduledTaskNew: return isKo ? "새 예약 작업" : "New scheduled task"
        case .settingsScheduledTaskEdit: return isKo ? "예약 작업 편집" : "Edit scheduled task"
        case .settingsScheduledTaskModel: return ""
        case .settingsProjectOverview: return isKo ? "프로젝트 개요" : "Project overview"
        case .settingsOrganization, .settingsProjectGrouping: return isKo ? "프로젝트 묶기" : "Project grouping"
        case .settingsThreads: return isKo ? "스레드 동작" : "Thread behavior"
        case .settingsFollowUp: return isKo ? "후속 메시지" : "Follow-ups"
        case .settingsArchive: return l10n(.threadsArchivedTitle)
        case .settingsMemory: return l10n(.memoryTitle)
        case .settingsProviderAccounts: return isKo ? "공급자 계정" : "Provider accounts"
        case .settingsSecretProviders: return isKo ? "1Password 계정" : "1Password accounts"
        case .settingsEnvironmentNewThreads: return GoatL10n.sourceText("New threads", locale: effectiveLocale)
        case .settingsEnvironmentSourceControl: return GoatL10n.sourceText("Source control", locale: effectiveLocale)
        case .settingsEnvironmentAgentBehavior: return GoatL10n.sourceText("Agent behavior", locale: effectiveLocale)
        case .settingsEnvironmentMaintenance: return GoatL10n.sourceText("Maintenance", locale: effectiveLocale)
        case .settingsAbout: return isKo ? "GOAT2 정보" : "About GOAT2"
        case .settingsClientStorage: return isKo ? "이 기기의 저장 공간" : "Storage on this device"
        case .settingsDiagnostics: return l10n(.diagnosticsTitle)
        case .settingsOpenSourceLicenses: return isKo ? "오픈소스 라이선스" : "Open source licenses"
        case .settingsOpenSourceLicense: return isKo ? "라이선스 고지" : "License notice"
        case .settingsLegal: return isKo ? "법적 고지" : "Legal"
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
