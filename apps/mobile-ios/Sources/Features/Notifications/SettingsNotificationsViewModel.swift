import Foundation
import Observation

/// Notifications settings (SettingsNotificationsRouteScreen.tsx plus the two sections it mounts).
/// Goat Bot rows follow GoatBotLocalNotificationsSettings.tsx. Host sections follow
/// HostNotificationSettingsSection.tsx and stay hidden until a service answers (lines 98-100).
@Observable
@MainActor
public final class SettingsNotificationsViewModel {
    public let preferences: SettingsPreferences
    public private(set) var permission: SettingsNotificationPermission = .checking
    public private(set) var alert: SettingsDeviceAlert?
    private var requesting = false
    private var testSent = false
    private var hostSnapshot: HostNotificationSettingsSnapshot?
    private var hostError: String?
    private var hostSaving = false

    @ObservationIgnored private let notifications: any LocalNotificationControlling
    @ObservationIgnored private let hostSettings: (any HostNotificationSettingsServing)?
    @ObservationIgnored private let timeZone: @MainActor () -> String?
    @ObservationIgnored private let onOpenSystemSettings: @MainActor () -> Void

    public init(
        preferences: SettingsPreferences,
        notifications: any LocalNotificationControlling,
        hostSettings: (any HostNotificationSettingsServing)? = nil,
        timeZone: @escaping @MainActor () -> String? = { TimeZone.current.identifier },
        onOpenSystemSettings: @escaping @MainActor () -> Void
    ) {
        self.preferences = preferences
        self.notifications = notifications
        self.hostSettings = hostSettings
        self.timeZone = timeZone
        self.onOpenSystemSettings = onOpenSystemSettings
    }

    public func load() async {
        permission = await notifications.currentPermission()
        hostSnapshot = await hostSettings?.read()
    }

    /// Combined switch value: preference on AND the system permission is enabled (tsx:27-28).
    private var botAlertsOn: Bool {
        preferences.document.resolvedGoatBotLocalAlerts && permission == .enabled
    }

    /// Preferences are already loaded (the store is synchronous). RN also disables while its atom is loading.
    private var botSwitchDisabled: Bool {
        requesting || permission == .checking || permission == .unsupported
    }

    public var sections: [SettingsDeviceSection] {
        var result = [goatBotSection]
        if let hostSnapshot {
            result.append(deliverySection(hostSnapshot))
            result.append(turnsSection(hostSnapshot))
            result.append(graceSection(hostSnapshot))
        }
        return result
    }

    public func perform(_ id: String) async {
        switch id {
        case "bot-alerts":
            await setBotAlerts(!botAlertsOn)
        case "allow-notifications":
            await setBotAlerts(true)
        case "open-system-settings":
            onOpenSystemSettings()
        case "send-test":
            await sendTest()
        case "quiet-hours":
            await setQuietEnabled(!currentSettings.resolvedQuietHours.enabled)
        case "needs-you":
            await save { $0.muteExemptNeedsYou.toggle() }
        case "phone-away":
            await save { $0.phoneOnlyWhenAway.toggle() }
        default:
            if id.hasPrefix("quiet-") {
                let parts = id.dropFirst("quiet-".count).split(separator: "-", maxSplits: 1).map(String.init)
                guard parts.count == 2 else { return }
                await selectQuiet(start: parts[0], end: parts[1])
            } else if id.hasPrefix("turn-"), let mode = TurnCompleteNotificationMode(rawValue: String(id.dropFirst("turn-".count))) {
                await save { $0.turnCompleteMode = mode }
            } else if id.hasPrefix("grace-"), let seconds = Int(id.dropFirst("grace-".count)) {
                await save { $0.heldEscalationSecs = seconds }
            }
        }
    }

    public func dismissAlert() { alert = nil }

    public func acceptAlert() async {
        let opensSettings = alert?.confirm == "Open settings"
        alert = nil
        if opensSettings { onOpenSystemSettings() }
    }

    private var currentSettings: HostNotificationSettings { hostSnapshot?.settings ?? HostNotificationSettings() }

    private var goatBotSection: SettingsDeviceSection {
        var rows = [
            SettingsDeviceRow(
                id: "bot-alerts", symbol: "bell.badge", title: "Bot alerts on this device",
                subtitle: "Show alerts from paired computers while GOAT is running.",
                isDisabled: botSwitchDisabled, kind: .toggle(isOn: botAlertsOn)
            ),
        ]
        if permission == .undetermined {
            rows.append(SettingsDeviceRow(
                id: "allow-notifications", symbol: "bell.badge", title: "Allow notifications",
                subtitle: "GOAT has not asked for notification permission on this device yet.",
                isDisabled: requesting, kind: .button
            ))
        }
        if permission == .disabled {
            rows.append(SettingsDeviceRow(
                id: "open-system-settings", symbol: "gearshape", title: "Open system notification settings",
                subtitle: "Notifications are off in system settings. Enable them there and return here to refresh automatically.",
                kind: .button
            ))
        }
        if botAlertsOn {
            rows.append(SettingsDeviceRow(
                id: "send-test", symbol: "bolt", title: "Send test notification",
                subtitle: testSent ? "Test notification sent." : nil, kind: .button
            ))
        }
        return SettingsDeviceSection(id: "goat-bot", title: "GOAT Bot", rows: rows)
    }

    private func deliverySection(_ snapshot: HostNotificationSettingsSnapshot) -> SettingsDeviceSection {
        let quiet = snapshot.settings.resolvedQuietHours
        let disabled = !snapshot.canWrite || hostSaving
        let subtitle = quiet.enabled
            ? "\(quiet.start) \u{2013} \(quiet.end)"
            : "Mute non-urgent alerts during your scheduled quiet window."
        var rows = [
            SettingsDeviceRow(
                id: "quiet-hours", symbol: "moon", title: "Quiet hours", subtitle: subtitle,
                isDisabled: disabled, kind: .toggle(isOn: quiet.enabled)
            ),
        ]
        if quiet.enabled {
            for window in HostNotificationSettings.quietWindows {
                let selected = quiet.start == window.start && quiet.end == window.end
                rows.append(SettingsDeviceRow(
                    id: "quiet-\(window.start)-\(window.end)",
                    title: "\(window.start) \u{2013} \(window.end)",
                    isDisabled: disabled, kind: .choice(selected: selected)
                ))
            }
            rows.append(SettingsDeviceRow(
                id: "needs-you", symbol: "exclamationmark.circle", title: "Needs you bypasses quiet hours",
                subtitle: "Still alert for approvals, questions, and sign-in codes.",
                isDisabled: disabled, kind: .toggle(isOn: snapshot.settings.muteExemptNeedsYou)
            ))
        }
        rows.append(SettingsDeviceRow(
            id: "phone-away", symbol: "iphone", title: "Only notify phone when away",
            subtitle: "Avoid buzzing your phone while you are actively using GOAT on desktop.",
            isDisabled: disabled, kind: .toggle(isOn: snapshot.settings.phoneOnlyWhenAway)
        ))
        return SettingsDeviceSection(id: "delivery", title: "Delivery & quiet hours", banner: hostError, rows: rows)
    }

    private func turnsSection(_ snapshot: HostNotificationSettingsSnapshot) -> SettingsDeviceSection {
        let disabled = !snapshot.canWrite || hostSaving
        let rows = TurnCompleteNotificationMode.allCases.map { mode in
            SettingsDeviceRow(
                id: "turn-\(mode.rawValue)", title: mode.label, isDisabled: disabled,
                kind: .choice(selected: snapshot.settings.turnCompleteMode == mode)
            )
        }
        return SettingsDeviceSection(id: "finished-turns", title: "Finished turns", rows: rows)
    }

    private func graceSection(_ snapshot: HostNotificationSettingsSnapshot) -> SettingsDeviceSection {
        let disabled = !snapshot.canWrite || hostSaving
        let rows = HostNotificationSettings.graceSeconds.map { seconds in
            SettingsDeviceRow(
                id: "grace-\(seconds)",
                title: seconds == 0 ? "Immediate" : "\(seconds)s",
                isDisabled: disabled,
                kind: .choice(selected: snapshot.settings.heldEscalationSecs == seconds)
            )
        }
        return SettingsDeviceSection(id: "desktop-grace", title: "Desktop grace before phone alert", rows: rows)
    }

    /// GoatBotLocalNotificationsSettings.tsx:29-54.
    private func setBotAlerts(_ value: Bool) async {
        if !value {
            preferences.update { $0.goatBotLocalAlerts = false }
            testSent = false
            return
        }
        requesting = true
        let outcome = await notifications.requestPermission()
        requesting = false
        switch outcome {
        case .granted:
            permission = .enabled
            preferences.update { $0.goatBotLocalAlerts = true }
        case .denied:
            permission = .disabled
            alert = SettingsDeviceAlert(
                title: "Notifications disabled",
                message: "Allow notifications for GOAT in system settings.",
                cancel: "Cancel", confirm: "Open settings"
            )
        case .failed:
            alert = SettingsDeviceAlert(
                title: "Notifications unavailable",
                message: "Could not request notification permission."
            )
        case .unsupported:
            break
        }
    }

    /// GoatBotLocalNotificationsSettings.tsx:56-68.
    private func sendTest() async {
        testSent = false
        if await notifications.sendTestNotification() {
            testSent = true
        } else {
            alert = SettingsDeviceAlert(
                title: "Notifications unavailable",
                message: "Could not send a test notification."
            )
        }
    }

    /// Enabling quiet hours stores the device zone when the window has none (tsx:157-167).
    private func setQuietEnabled(_ enabled: Bool) async {
        await save { settings in
            var quiet = settings.resolvedQuietHours
            let zone = quiet.timezone ?? (enabled ? timeZone() : nil)
            quiet.enabled = enabled
            if let zone { quiet.timezone = zone }
            settings.quietHours = quiet
        }
    }

    private func selectQuiet(start: String, end: String) async {
        await save { settings in
            var quiet = settings.resolvedQuietHours
            quiet.start = start
            quiet.end = end
            settings.quietHours = quiet
        }
    }

    /// Optimistic write, then the computer's copy, or the previous value plus the error (tsx:102-124).
    private func save(_ change: (inout HostNotificationSettings) -> Void) async {
        guard var snapshot = hostSnapshot, snapshot.canWrite, !hostSaving, let hostSettings else { return }
        let previous = snapshot
        change(&snapshot.settings)
        hostSnapshot = snapshot
        hostSaving = true
        hostError = nil
        let result = await hostSettings.update(snapshot.settings)
        hostSaving = false
        switch result {
        case .saved(let settings):
            hostSnapshot = HostNotificationSettingsSnapshot(settings: settings, canWrite: snapshot.canWrite)
            hostError = nil
        case .failed(let message):
            hostSnapshot = previous
            hostError = (message?.isEmpty == false) ? message : "The computer did not save the setting."
        }
    }
}
