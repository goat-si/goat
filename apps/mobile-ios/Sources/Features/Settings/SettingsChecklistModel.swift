import Foundation

/// Notification permission on this device (RN useNotificationPermissionStatus).
public enum SettingsNotificationPermission: Equatable, Sendable {
    case checking
    case undetermined
    case enabled
    case disabled
    case unsupported
}

public enum SettingsChecklistStep: String, Equatable, Sendable {
    case pairMachine = "pair_machine"
    case verifyConnection = "verify_connection"
    case notifications
    case account
    case providers
    case computerUse = "computer_use"
}

public enum SettingsChecklistStatus: Equatable, Sendable {
    case done
    case attention
    case skipped
    case pending
}

public struct SettingsChecklistInput: Equatable, Sendable {
    public var pairedCount: Int
    public var onlineCount: Int
    public var hasErroredMachine: Bool
    public var notificationPermission: SettingsNotificationPermission
    public var goatBotLocalAlerts: Bool?
    public var dismissed: Bool
    public var computerUse: SettingsComputerUseStatus?
    /// First connected machine, where the Computer Use step opens.
    public var liveMachineID: String?

    public init(
        pairedCount: Int, onlineCount: Int, hasErroredMachine: Bool,
        notificationPermission: SettingsNotificationPermission, goatBotLocalAlerts: Bool?, dismissed: Bool,
        computerUse: SettingsComputerUseStatus?, liveMachineID: String?
    ) {
        self.pairedCount = pairedCount
        self.onlineCount = onlineCount
        self.hasErroredMachine = hasErroredMachine
        self.notificationPermission = notificationPermission
        self.goatBotLocalAlerts = goatBotLocalAlerts
        self.dismissed = dismissed
        self.computerUse = computerUse
        self.liveMachineID = liveMachineID
    }
}

public struct SettingsChecklistItem: Identifiable, Equatable, Sendable {
    public let step: SettingsChecklistStep
    public let status: SettingsChecklistStatus
    public let request: SettingsRouteRequest
    public var id: String { step.rawValue }
    public var completed: Bool { status == .done }

    /// MobileSetupChecklistSection.tsx:28-43.
    public var title: String {
        switch step {
        case .pairMachine: "Pair a computer"
        case .verifyConnection: "Verify live connection"
        case .notifications: "Enable notifications"
        case .account: "Sign in to GOAT Account"
        case .providers: "Connect an AI provider"
        case .computerUse: "Set up Computer Use"
        }
    }

    public func localizedTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        switch step {
        case .pairMachine:
            return GoatL10n.string(forKey: "settings_checklist_pair_computer", defaultValue: title, locale: locale)
        case .verifyConnection:
            return GoatL10n.string(forKey: "settings_checklist_verify_connection", defaultValue: title, locale: locale)
        case .notifications:
            return GoatL10n.string(.notificationsEnable, locale: locale)
        case .account, .providers, .computerUse:
            return title
        }
    }

    /// MobileSetupChecklistSection.tsx:45-60.
    public var description: String {
        switch step {
        case .pairMachine: "Scan a QR code or paste a link from GOAT on your computer."
        case .verifyConnection: "Confirm your paired computer is online and reachable."
        case .notifications: "Receive alerts when an agent finishes or needs your input."
        case .account: "Sync paired machines over relay and manage account settings."
        case .providers: "Configure provider accounts on your connected host."
        case .computerUse: "Configure desktop automation on your host computer."
        }
    }

    /// MobileSetupChecklistSection.tsx:62-73.
    public var statusLabel: String {
        switch status {
        case .done: "Done"
        case .attention: "Needs attention"
        case .skipped: "Skipped"
        case .pending: "Not set up"
        }
    }

    public func localizedStatusLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        switch status {
        case .done:
            return GoatL10n.string(.actionDone, locale: locale)
        case .attention:
            return GoatL10n.string(forKey: "settings_checklist_needs_attention", defaultValue: statusLabel, locale: locale)
        case .skipped:
            return GoatL10n.string(forKey: "settings_checklist_skipped", defaultValue: statusLabel, locale: locale)
        case .pending:
            return GoatL10n.string(forKey: "settings_checklist_not_set_up", defaultValue: statusLabel, locale: locale)
        }
    }

    /// MobileSetupChecklistSection.tsx:75-80.
    public var symbol: String {
        switch status {
        case .done: "checkmark.circle"
        case .attention: "exclamationmark.circle"
        case .skipped: "circle.dashed"
        case .pending: "circle"
        }
    }
}

/// Recovery prompt when a prior onboarding checkpoint was interrupted (MobileSetupChecklistSection.tsx:287-305).
public enum SettingsChecklistRecoveryAction: Equatable, Sendable {
    case none
    case resume
    case escapeHatch

    public var message: String? {
        switch self {
        case .none:
            nil
        case .resume:
            "Previous setup progress was interrupted. Finish remaining steps below or reset progress."
        case .escapeHatch:
            "Setup restarted several times on the same step. You can continue using Settings or reset saved progress."
        }
    }

    public static func derive(checkpointJSON: String?) -> SettingsChecklistRecoveryAction {
        guard let checkpointJSON, !checkpointJSON.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              let data = checkpointJSON.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return .none
        }
        if (object["completed"] as? Bool) == true { return .none }
        let restartCount = (object["restartCount"] as? Int) ?? (object["retryCount"] as? Int) ?? 0
        if restartCount >= 3 { return .escapeHatch }
        if object["currentStep"] != nil || object["step"] != nil || object["status"] as? String == "interrupted" {
            return .resume
        }
        return .none
    }
}

public struct SettingsChecklist: Equatable, Sendable {
    public let items: [SettingsChecklistItem]
    public let collapsed: Bool

    public var completedCount: Int { items.filter(\.completed).count }
    public var totalCount: Int { items.count }
    public var allDone: Bool { totalCount > 0 && completedCount == totalCount }

    public var progressText: String {
        allDone ? "All setup steps complete" : "\(completedCount) of \(totalCount) complete"
    }

    public func localizedProgressText(locale: Locale = GoatL10n.activeLocale) -> String {
        if allDone {
            return GoatL10n.string(
                forKey: "settings_checklist_all_done",
                defaultValue: "All setup steps complete",
                locale: locale
            )
        }
        let template = GoatL10n.string(
            forKey: "settings_checklist_progress",
            defaultValue: "%1$d of %2$d complete",
            locale: locale
        )
        return String(format: template, locale: locale, completedCount, totalCount)
    }
}

/// Port of deriveOnboardingChecklist for the mobile surface (packages/goat2-client/src/onboarding/checklist.ts:60-102)
/// with the step signals of MobileSetupChecklistSection.tsx:150-185 for a GOAT 2 host. The account and provider steps
/// follow showAccountRow / showServerSettingsSection, which are false for GOAT 2 hosts, so they never apply.
public enum SettingsChecklistModel {
    public static func derive(_ input: SettingsChecklistInput) -> SettingsChecklist {
        struct Signal {
            let step: SettingsChecklistStep
            let completed: Bool
            var skipped = false
            var hasError = false
            let request: SettingsRouteRequest
        }
        var signals: [Signal] = [
            Signal(step: .pairMachine, completed: input.pairedCount > 0,
                   request: SettingsRouteRequest(.settingsEnvironmentNew, params: ["intent": "hub"])),
            Signal(step: .verifyConnection, completed: input.onlineCount > 0,
                   hasError: input.pairedCount > 0 && input.onlineCount == 0 && input.hasErroredMachine,
                   request: SettingsRouteRequest(.settingsEnvironments)),
            Signal(step: .notifications,
                   completed: input.notificationPermission == .enabled && input.goatBotLocalAlerts != false,
                   skipped: input.notificationPermission == .disabled,
                   request: SettingsRouteRequest(.settingsNotifications)),
        ]
        if let computerUse = input.computerUse, computerUse.platformSupported {
            let request = input.liveMachineID.map {
                SettingsRouteRequest(.settingsEnvironmentDetail, params: ["environmentId": $0])
            } ?? SettingsRouteRequest(.settingsEnvironments)
            signals.append(Signal(step: .computerUse, completed: computerUse.ready, request: request))
        }
        let items = signals.map { signal -> SettingsChecklistItem in
            let status: SettingsChecklistStatus =
                signal.completed ? .done : signal.hasError ? .attention : signal.skipped ? .skipped : .pending
            return SettingsChecklistItem(step: signal.step, status: status, request: signal.request)
        }
        let allDone = !items.isEmpty && items.allSatisfy(\.completed)
        return SettingsChecklist(items: items, collapsed: input.dismissed || allDone)
    }
}
