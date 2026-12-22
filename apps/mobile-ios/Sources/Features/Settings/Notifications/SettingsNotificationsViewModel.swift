import Foundation
import Observation

/// Keeps the client's lock-screen privacy equal to the saved preference. The client holds its copy in memory and starts
/// at safe_generic, so the saved choice is sent at app start, when the page loads and on every change.
@MainActor
enum SettingsNotificationPrivacySync {
    typealias Update = @MainActor (NotificationPrivacyMode) async throws -> NotificationPrivacyMode

    static func mode(_ preferences: SettingsPreferences) -> NotificationPrivacyMode {
        preferences.document.resolvedGoatBotLockScreenPreview == .full ? .fullPreview : .safeGeneric
    }

    /// Sends the saved choice, and again when it changed while the call was waiting, so the newest one always wins.
    static func push(_ preferences: SettingsPreferences, update: Update) async throws {
        var sent: NotificationPrivacyMode?
        while sent != mode(preferences) {
            let next = mode(preferences)
            _ = try await update(next)
            sent = next
        }
    }

    /// App start: sends a saved "full" once the client accepts it. A locked phone refuses calls until its data is
    /// readable, so a refusal waits for the next workspace change. Safe generic is already the client's start value.
    /// The app's document is still loading when the pages are built, so the saved choice is read once it has loaded.
    @discardableResult
    static func restore(
        _ preferences: SettingsPreferences, center: NotificationCenter = .default, update: @escaping Update
    ) -> Task<Void, Never>? {
        guard !preferences.isHydrated || mode(preferences) == .fullPreview else { return nil }
        return Task {
            await preferences.waitUntilHydrated()
            guard mode(preferences) == .fullPreview else { return }
            RustPreferencesStore.shared.applyPatch(["notificationPrivacy": NotificationPrivacyMode.fullPreview.rawValue])
            let (changes, continuation) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
            let observer = center.addObserver(forName: .goatLiveWorkspaceDidChange, object: nil, queue: nil) { _ in
                continuation.yield()
            }
            defer { center.removeObserver(observer) }
            continuation.yield()
            for await _ in changes {
                if (try? await push(preferences, update: update)) != nil { return }
            }
        }
    }
}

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
    private var alertOpensSystemSettings = false
    private var hostSnapshot: HostNotificationSettingsSnapshot?
    private var hostError: String?
    private var hostSaving = false
    /// "Alerts from agents" saves on its own (GoatBotLocalNotificationsSettings.tsx:69-72).
    private var agentSaving = false
    private var agentError: String?

    @ObservationIgnored private let notifications: any LocalNotificationControlling
    @ObservationIgnored private let hostSettings: (any HostNotificationSettingsServing)?
    @ObservationIgnored private let updatePrivacy: SettingsNotificationPrivacySync.Update?
    @ObservationIgnored private let timeZone: @MainActor () -> String?
    @ObservationIgnored private let onOpenSystemSettings: @MainActor () -> Void

    public init(
        preferences: SettingsPreferences,
        notifications: any LocalNotificationControlling,
        hostSettings: (any HostNotificationSettingsServing)? = nil,
        updatePrivacy: (@MainActor (NotificationPrivacyMode) async throws -> NotificationPrivacyMode)? = nil,
        timeZone: @escaping @MainActor () -> String? = { TimeZone.current.identifier },
        onOpenSystemSettings: @escaping @MainActor () -> Void
    ) {
        self.preferences = preferences
        self.notifications = notifications
        self.hostSettings = hostSettings
        self.updatePrivacy = updatePrivacy
        self.timeZone = timeZone
        self.onOpenSystemSettings = onOpenSystemSettings
    }

    public func load() async {
        permission = await notifications.currentPermission()
        // A refusal here keeps the saved choice; the start-up restore or the next visit sends it again.
        if let updatePrivacy { try? await SettingsNotificationPrivacySync.push(preferences, update: updatePrivacy) }
        hostSnapshot = await hostSettings?.read()
    }

    /// Re-reads system notification permission when returning from iOS Settings.
    public func refreshPermission() async {
        permission = await notifications.currentPermission()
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
        sections(locale: nil)
    }

    public func sections(locale: Locale? = nil) -> [SettingsDeviceSection] {
        let effectiveLocale = locale ?? GoatL10n.activeLocale
        var result = [goatBotSection(locale: effectiveLocale)]
        if let hostSnapshot {
            result.append(agentSection(hostSnapshot, locale: effectiveLocale))
            result.append(deliverySection(hostSnapshot, locale: effectiveLocale))
            result.append(privacySection(hostSnapshot, locale: effectiveLocale))
            result.append(turnsSection(hostSnapshot, locale: effectiveLocale))
            result.append(graceSection(hostSnapshot, locale: effectiveLocale))
        }
        return result
    }

    public func perform(_ id: String) async {
        switch id {
        case "bot-alerts":
            await setBotAlerts(!botAlertsOn)
        case "lock-screen-privacy":
            // On means hide (GoatBotLocalNotificationsSettings.tsx:219-226): turning it off writes "full".
            let hidden = preferences.document.resolvedGoatBotLockScreenPreview != .full
            await setLockScreenPreview(hidden ? .full : .safeGeneric)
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
        case "hide-previews":
            await save { $0.hidePreviews.toggle() }
        default:
            if id.hasPrefix("quiet-") {
                let parts = id.dropFirst("quiet-".count).split(separator: "-", maxSplits: 1).map(String.init)
                guard parts.count == 2 else { return }
                await selectQuiet(start: parts[0], end: parts[1])
            } else if id.hasPrefix("agent-scope-"), let scope = AgentNotificationScope(rawValue: String(id.dropFirst("agent-scope-".count))) {
                await setAgentScope(scope)
            } else if id.hasPrefix("turn-"), let mode = TurnCompleteNotificationMode(rawValue: String(id.dropFirst("turn-".count))) {
                await save { $0.turnCompleteMode = mode }
            } else if id.hasPrefix("grace-"), let seconds = Int(id.dropFirst("grace-".count)) {
                await save { $0.heldEscalationSecs = seconds }
            }
        }
    }

    private func setLockScreenPreview(_ next: GoatBotLockScreenPreview) async {
        let previous = preferences.document.goatBotLockScreenPreview
        saveLockScreenPreview(next)
        guard let updatePrivacy else { return }
        do {
            try await SettingsNotificationPrivacySync.push(preferences, update: updatePrivacy)
        } catch {
            // A later tap may already have changed it again; only this change is put back.
            guard preferences.document.goatBotLockScreenPreview == next else { return }
            saveLockScreenPreview(previous)
            alertOpensSystemSettings = false
            alert = SettingsDeviceAlert(
                title: SettingsL10n.pair(en: "Lock screen setting not changed", ko: "잠금 화면 설정을 변경하지 못함"),
                message: SettingsL10n.pair(en: "GOAT could not apply this setting. Try again.", ko: "GOAT가 이 설정을 적용하지 못했습니다. 다시 시도해 주세요.")
            )
        }
    }

    private func saveLockScreenPreview(_ value: GoatBotLockScreenPreview?) {
        preferences.update { $0.goatBotLockScreenPreview = value }
        RustPreferencesStore.shared.applyPatch(["notificationPrivacy": SettingsNotificationPrivacySync.mode(preferences).rawValue])
    }

    public func dismissAlert() {
        alert = nil
        alertOpensSystemSettings = false
    }

    public func acceptAlert() async {
        let opensSettings = alertOpensSystemSettings || alert?.confirm == "Open settings"
        alert = nil
        alertOpensSystemSettings = false
        if opensSettings { onOpenSystemSettings() }
    }

    private var currentSettings: HostNotificationSettings { hostSnapshot?.settings ?? HostNotificationSettings() }

    private func goatBotSection(locale: Locale) -> SettingsDeviceSection {
        var rows = [
            SettingsDeviceRow(
                id: "bot-alerts", symbol: "bell.badge",
                title: SettingsL10n.string("notifications_bot_alerts_title", en: "Bot alerts on this device", ko: "이 기기에서 봇 알림", locale: locale),
                subtitle: SettingsL10n.string("notifications_bot_alerts_subtitle", en: "Show alerts from paired computers while GOAT is running.", ko: "GOAT가 실행 중일 때 페어링된 컴퓨터의 알림을 표시합니다.", locale: locale),
                isDisabled: botSwitchDisabled, kind: .toggle(isOn: botAlertsOn)
            ),
            // Always shown; RN disables it only while preferences load, and this store is synchronous.
            SettingsDeviceRow(
                id: "lock-screen-privacy", symbol: "eye.slash",
                title: GoatL10n.string(.notificationsLockScreenHideTitle, locale: locale),
                subtitle: GoatL10n.string(.notificationsLockScreenHideDetail, locale: locale),
                kind: .toggle(isOn: preferences.document.resolvedGoatBotLockScreenPreview != .full)
            ),
        ]
        if permission == .undetermined {
            rows.append(SettingsDeviceRow(
                id: "allow-notifications", symbol: "bell.badge",
                title: SettingsL10n.string("notifications_allow_title", en: "Allow notifications", ko: "알림 허용", locale: locale),
                subtitle: SettingsL10n.string("notifications_allow_subtitle", en: "GOAT has not asked for notification permission on this device yet.", ko: "GOAT가 아직 이 기기에서 알림 권한을 요청하지 않았습니다.", locale: locale),
                isDisabled: requesting, kind: .button
            ))
        }
        if permission == .disabled {
            rows.append(SettingsDeviceRow(
                id: "open-system-settings", symbol: "gearshape",
                title: SettingsL10n.string("notifications_open_system_settings_title", en: "Open system notification settings", ko: "시스템 알림 설정 열기", locale: locale),
                subtitle: SettingsL10n.string("notifications_open_system_settings_subtitle", en: "Notifications are off in system settings. Enable them there and return here to refresh automatically.", ko: "시스템 설정에서 알림이 꺼져 있습니다. 시스템 설정에서 켠 뒤 돌아오면 자동으로 새로고침됩니다.", locale: locale),
                kind: .button
            ))
        }
        if botAlertsOn {
            rows.append(SettingsDeviceRow(
                id: "send-test", symbol: "bolt",
                title: SettingsL10n.string("notifications_send_test_title", en: "Send test notification", ko: "테스트 알림 보내기", locale: locale),
                subtitle: testSent ? SettingsL10n.string("notifications_send_test_sent", en: "Test notification sent.", ko: "테스트 알림을 보냈습니다.", locale: locale) : nil,
                kind: .button
            ))
        }
        return SettingsDeviceSection(id: "goat-bot", title: "GOAT Bot", rows: rows)
    }

    /// "Alerts from agents" (GoatBotLocalNotificationsSettings.tsx:129-148): a computer that omits the scope means all.
    private func agentSection(_ snapshot: HostNotificationSettingsSnapshot, locale: Locale) -> SettingsDeviceSection {
        let scope = snapshot.settings.agentScope ?? .allAgents
        let disabled = !snapshot.canWrite || agentSaving
        let rows: [SettingsDeviceRow] = [
            SettingsDeviceRow(
                id: "agent-scope-\(AgentNotificationScope.allAgents.rawValue)",
                title: GoatL10n.string(.notificationsAgentScopeAll, locale: locale),
                subtitle: GoatL10n.string(.notificationsAgentScopeAllDetail, locale: locale),
                isDisabled: disabled, kind: .choice(selected: scope == .allAgents)
            ),
            SettingsDeviceRow(
                id: "agent-scope-\(AgentNotificationScope.ownedAgentsOnly.rawValue)",
                title: GoatL10n.string(.notificationsAgentScopeOwned, locale: locale),
                subtitle: GoatL10n.string(.notificationsAgentScopeOwnedDetail, locale: locale),
                isDisabled: disabled, kind: .choice(selected: scope == .ownedAgentsOnly)
            ),
        ]
        return SettingsDeviceSection(
            id: "agent-alerts", title: GoatL10n.string(.notificationsAgentAlertsTitle, locale: locale), banner: agentError, rows: rows
        )
    }

    /// GoatBotLocalNotificationsSettings.tsx:90-127: read the computer's settings, update them with the new scope,
    /// then read back, because an older computer echoes the request while dropping a key it does not know.
    private func setAgentScope(_ next: AgentNotificationScope) async {
        guard var snapshot = hostSnapshot, snapshot.canWrite, !agentSaving, let hostSettings else { return }
        let previous = snapshot.settings.agentScope ?? .allAgents
        guard next != previous else { return }
        snapshot.settings.agentScope = next
        hostSnapshot = snapshot
        agentSaving = true
        agentError = nil
        var saved: AgentNotificationScope?
        var refusal: String?
        if let current = await hostSettings.read() {
            var payload = current.settings
            payload.agentScope = next
            switch await hostSettings.update(payload) {
            case .saved:
                if let readBack = await hostSettings.read() { saved = readBack.settings.agentScope ?? .allAgents }
            case .failed(let message):
                refusal = message
            }
        }
        agentSaving = false
        let resolvedScope = saved == next ? next : (saved ?? previous)
        hostSnapshot?.settings.agentScope = resolvedScope
        RustPreferencesStore.shared.applyPatch([
            "agentVisibility": resolvedScope == .ownedAgentsOnly ? "owned_agents_only" : "all_workspace_agents",
        ])
        if saved != next {
            if saved != nil {
                agentError = GoatL10n.string(.notificationsAgentScopeUpdateHost)
            } else if let refusal, !refusal.isEmpty {
                agentError = refusal
            } else {
                agentError = GoatL10n.string(.settingsHostSettingNotSaved)
            }
        }
    }

    private func deliverySection(_ snapshot: HostNotificationSettingsSnapshot, locale: Locale) -> SettingsDeviceSection {
        let quiet = snapshot.settings.resolvedQuietHours
        let disabled = !snapshot.canWrite || hostSaving
        let subtitle = quiet.enabled
            ? "\(quiet.start) \u{2013} \(quiet.end)"
            : SettingsL10n.string("notifications_quiet_hours_subtitle", en: "Mute non-urgent alerts during your scheduled quiet window.", ko: "설정한 방해 금지 시간 동안 긴급하지 않은 알림을 무음으로 전환합니다.", locale: locale)
        var rows = [
            SettingsDeviceRow(
                id: "quiet-hours", symbol: "moon",
                title: SettingsL10n.string("notifications_quiet_hours_title", en: "Quiet hours", ko: "방해 금지 시간", locale: locale),
                subtitle: subtitle,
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
                id: "needs-you", symbol: "exclamationmark.circle",
                title: SettingsL10n.string("notifications_needs_you_bypasses_title", en: "Needs you bypasses quiet hours", ko: "확인 필요 알림은 방해 금지 예외", locale: locale),
                subtitle: SettingsL10n.string("notifications_needs_you_bypasses_subtitle", en: "Still alert for approvals, questions, and sign-in codes.", ko: "승인, 질문, 로그인 코드 알림은 방해 금지 시간에도 계속 표시합니다.", locale: locale),
                isDisabled: disabled, kind: .toggle(isOn: snapshot.settings.muteExemptNeedsYou)
            ))
        }
        rows.append(SettingsDeviceRow(
            id: "phone-away", symbol: "iphone",
            title: SettingsL10n.string("notifications_phone_only_away_title", en: "Only notify phone when away", ko: "자리 비움일 때만 휴대폰 알림", locale: locale),
            subtitle: SettingsL10n.string("notifications_phone_only_away_subtitle", en: "Avoid buzzing your phone while you are actively using GOAT on desktop.", ko: "데스크톱에서 GOAT를 사용 중일 때는 휴대폰 알림을 보내지 않습니다.", locale: locale),
            isDisabled: disabled, kind: .toggle(isOn: snapshot.settings.phoneOnlyWhenAway)
        ))
        return SettingsDeviceSection(
            id: "delivery",
            title: SettingsL10n.string("notifications_delivery_section_title", en: "Delivery & quiet hours", ko: "전달 및 방해 금지 시간", locale: locale),
            banner: hostError,
            rows: rows
        )
    }

    /// Host push/desktop preview redaction (`HostNotificationSettings.hidePreviews`, PR #6886).
    private func privacySection(_ snapshot: HostNotificationSettingsSnapshot, locale: Locale) -> SettingsDeviceSection {
        let disabled = !snapshot.canWrite || hostSaving
        let rows = [
            SettingsDeviceRow(
                id: "hide-previews",
                symbol: "eye.slash",
                title: SettingsL10n.string("notifications_hide_previews_title", en: "Hide notification previews", ko: "알림 미리보기 숨기기", locale: locale),
                subtitle: SettingsL10n.string("notifications_hide_previews_description", en: "Hide message snippets in push and desktop notifications, showing a generic update instead.", ko: "푸시 및 데스크톱 알림에서 메시지 내용을 숨기고 일반 업데이트 문구로 표시합니다.", locale: locale),
                isDisabled: disabled,
                kind: .toggle(isOn: snapshot.settings.hidePreviews)
            ),
        ]
        return SettingsDeviceSection(
            id: "privacy",
            title: SettingsL10n.string("notifications_privacy_section_title", en: "Privacy", ko: "개인정보 보호", locale: locale),
            rows: rows
        )
    }

    private func turnsSection(_ snapshot: HostNotificationSettingsSnapshot, locale: Locale) -> SettingsDeviceSection {
        let disabled = !snapshot.canWrite || hostSaving
        let rows = TurnCompleteNotificationMode.allCases.map { mode in
            SettingsDeviceRow(
                id: "turn-\(mode.rawValue)", title: mode.localizedLabel(locale: locale), isDisabled: disabled,
                kind: .choice(selected: snapshot.settings.turnCompleteMode == mode)
            )
        }
        return SettingsDeviceSection(
            id: "finished-turns",
            title: SettingsL10n.string("notifications_finished_turns_title", en: "Finished turns", ko: "완료된 턴", locale: locale),
            rows: rows
        )
    }

    private func graceSection(_ snapshot: HostNotificationSettingsSnapshot, locale: Locale) -> SettingsDeviceSection {
        let disabled = !snapshot.canWrite || hostSaving
        let immediateLabel = SettingsL10n.string("notifications_grace_immediate", en: "Immediate", ko: "즉시", locale: locale)
        let rows = HostNotificationSettings.graceSeconds.map { seconds in
            SettingsDeviceRow(
                id: "grace-\(seconds)",
                title: seconds == 0 ? immediateLabel : (GoatL10n.isKoreanLocale(locale) ? "\(seconds)초" : "\(seconds)s"),
                isDisabled: disabled,
                kind: .choice(selected: snapshot.settings.heldEscalationSecs == seconds)
            )
        }
        return SettingsDeviceSection(
            id: "desktop-grace",
            title: SettingsL10n.string("notifications_desktop_grace_title", en: "Desktop grace before phone alert", ko: "휴대폰 알림 전 데스크톱 대기 시간", locale: locale),
            rows: rows
        )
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
            alertOpensSystemSettings = true
            alert = SettingsDeviceAlert(
                title: SettingsL10n.pair(en: "Notifications disabled", ko: "알림이 비활성화됨"),
                message: SettingsL10n.pair(en: "Allow notifications for GOAT in system settings.", ko: "시스템 설정에서 GOAT 알림을 허용해 주세요."),
                cancel: GoatL10n.string(.actionCancel),
                confirm: SettingsL10n.pair(en: "Open settings", ko: "설정 열기")
            )
        case .failed:
            alertOpensSystemSettings = false
            alert = SettingsDeviceAlert(
                title: SettingsL10n.pair(en: "Notifications unavailable", ko: "알림을 사용할 수 없음"),
                message: SettingsL10n.pair(en: "Could not request notification permission.", ko: "알림 권한을 요청하지 못했습니다.")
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
            alertOpensSystemSettings = false
            alert = SettingsDeviceAlert(
                title: SettingsL10n.pair(en: "Notifications unavailable", ko: "알림을 사용할 수 없음"),
                message: SettingsL10n.pair(en: "Could not send a test notification.", ko: "테스트 알림을 보내지 못했습니다.")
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

    /// Optimistic write, then the computer's copy, or the previous value plus the error
    /// (HostNotificationSettingsSection.tsx:102-139 at goat2 #6446). The computer is read first and its agent scope
    /// replaces the local copy, so saving another field never widens "Only my agents" back to all; a failed read
    /// sends nothing.
    private func save(_ change: (inout HostNotificationSettings) -> Void) async {
        guard var snapshot = hostSnapshot, snapshot.canWrite, !hostSaving, let hostSettings else { return }
        let previous = snapshot
        change(&snapshot.settings)
        hostSnapshot = snapshot
        hostSaving = true
        hostError = nil
        guard let current = await hostSettings.read() else {
            hostSaving = false
            hostSnapshot = previous
            hostError = GoatL10n.string(.settingsHostSettingNotSaved)
            return
        }
        var outgoing = snapshot.settings
        outgoing.agentScope = current.settings.agentScope
        let result = await hostSettings.update(outgoing)
        hostSaving = false
        switch result {
        case .saved(let settings):
            hostSnapshot = HostNotificationSettingsSnapshot(settings: settings, canWrite: snapshot.canWrite)
            hostError = nil
            // RN HostNotificationSettingsSection.tsx:131-133: prompt once if permission was never asked.
            if permission == .undetermined {
                let outcome = await notifications.requestPermission()
                if outcome == .granted {
                    permission = .enabled
                } else if outcome == .denied {
                    permission = .disabled
                }
            }
        case .failed(let message):
            hostSnapshot = previous
            hostError = (message?.isEmpty == false) ? message : GoatL10n.string(.settingsHostSettingNotSaved)
        }
    }
}
