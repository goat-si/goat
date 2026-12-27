import Foundation
import SwiftUI
import Testing
import XCTest
@testable import GoatMobileiOSCore

// Behavior of the device Settings pages, checked against the RN screens:
// GoatBotLocalNotificationsSettings.tsx, HostNotificationSettingsSection.tsx,
// SettingsAboutRouteScreen.tsx, diagnostics/SettingsDiagnosticsRouteScreen.tsx,
// SettingsLegalDocumentRouteScreen.tsx, SettingsOpenSourceLicensesRouteScreen.tsx,
// SettingsClientStorageRouteScreen.tsx.
@MainActor
private final class ScriptedLocalNotifications: LocalNotificationControlling {
    var permission: SettingsNotificationPermission
    var outcome: LocalNotificationRequestOutcome = .granted
    var sendSucceeds = true
    private(set) var requests = 0
    private(set) var sends = 0
    init(_ permission: SettingsNotificationPermission) { self.permission = permission }
    func currentPermission() async -> SettingsNotificationPermission { permission }
    func requestPermission() async -> LocalNotificationRequestOutcome {
        requests += 1
        return outcome
    }
    func sendTestNotification() async -> Bool {
        sends += 1
        return sendSucceeds
    }
}

@MainActor
private final class ScriptedHostNotifications: HostNotificationSettingsServing {
    var snapshot: HostNotificationSettingsSnapshot?
    var nextUpdate: HostNotificationSettingsUpdate?
    private(set) var updates: [HostNotificationSettings] = []
    func read() async -> HostNotificationSettingsSnapshot? { snapshot }
    func update(_ settings: HostNotificationSettings) async -> HostNotificationSettingsUpdate {
        updates.append(settings)
        return nextUpdate ?? .saved(settings)
    }
}

@MainActor
final class Opened {
    var routes: [SettingsRouteRequest] = []
    var urls: [URL] = []
    var systemSettings = 0
    var closed = 0
    func route(_ route: SettingsRouteRequest) { routes.append(route) }
    func url(_ url: URL) { urls.append(url) }
    func system() { systemSettings += 1 }
    func close() { closed += 1 }
}

@MainActor
private final class FixedCrashes: CrashLogSource {
    var snapshot: CrashLogSnapshot
    init(_ snapshot: CrashLogSnapshot) { self.snapshot = snapshot }
    func load() async -> CrashLogSnapshot { snapshot }
}

@MainActor
private final class FixedStreams: StreamDiagnosticsSource {
    var report: String
    var rows: [String]
    init(report: String, rows: [String]) { self.report = report; self.rows = rows }
    func currentReport() -> String { report }
    func lines() -> [String] { rows }
}

@MainActor
private final class MemoryCopier: SettingsReportCopying {
    var text: String?
    var ok = true
    func copy(_ text: String) -> Bool {
        if ok { self.text = text }
        return ok
    }
}

struct ScriptedStorageError: Error {}

@MainActor
final class ScriptedStorage: ClientStorageServing {
    var snapshot: ClientStorageSnapshot
    var failLoad = false
    var failClear = false
    private(set) var clearedAll = 0
    private(set) var clearedEnvironments: [String] = []
    init(_ snapshot: ClientStorageSnapshot) { self.snapshot = snapshot }
    func load() async throws -> ClientStorageSnapshot {
        if failLoad { throw ScriptedStorageError() }
        return snapshot
    }
    func clearAll() async throws -> ClientStorageSnapshot {
        clearedAll += 1
        if failClear { throw ScriptedStorageError() }
        snapshot = ClientStorageSnapshot(environments: [], payloadBytes: 0, recordCount: 0)
        return snapshot
    }
    func clearEnvironment(_ id: String) async throws -> ClientStorageSnapshot {
        clearedEnvironments.append(id)
        if failClear { throw ScriptedStorageError() }
        snapshot.environments.removeAll { $0.id == id }
        snapshot.payloadBytes = snapshot.environments.reduce(0) { $0 + $1.payloadBytes }
        snapshot.recordCount = snapshot.environments.count
        return snapshot
    }
}

@MainActor
final class FixedLicenses: OpenSourceLicenseProviding {
    var manifest: OpenSourceLicenseManifest?
    func loadManifest() -> OpenSourceLicenseManifest? { manifest }
}

private func row(_ sections: [SettingsDeviceSection], _ id: String) -> SettingsDeviceRow? {
    sections.flatMap(\.rows).first { $0.id == id }
}

private func section(_ sections: [SettingsDeviceSection], _ id: String) -> SettingsDeviceSection? {
    sections.first { $0.id == id }
}

@MainActor
private func notificationsModel(
    permission: SettingsNotificationPermission,
    host: ScriptedHostNotifications? = nil,
    storage: MemoryPreferenceStorage = MemoryPreferenceStorage(),
    opened: Opened,
    zone: String? = "Asia/Seoul"
) -> (SettingsNotificationsViewModel, ScriptedLocalNotifications) {
    let local = ScriptedLocalNotifications(permission)
    let model = SettingsNotificationsViewModel(
        preferences: SettingsPreferences(storage: storage),
        notifications: local,
        hostSettings: host,
        timeZone: { zone },
        onOpenSystemSettings: { opened.system() }
    )
    return (model, local)
}

@MainActor
@Suite("Settings device pages")
struct SettingsDevicePagesTests {
    @Test func undeterminedPermissionShowsAllowRowAndDisablesNothingElse() async {
        let opened = Opened()
        let (model, _) = notificationsModel(permission: .undetermined, opened: opened)
        await model.load()
        let sections = model.sections
        #expect(section(sections, "goat-bot")?.title == "GOAT Bot")
        #expect(row(sections, "bot-alerts")?.title == "Bot alerts on this device")
        #expect(row(sections, "bot-alerts")?.subtitle == "Show alerts from paired computers while GOAT is running.")
        #expect(row(sections, "bot-alerts")?.symbol == "bell.badge")
        #expect(row(sections, "bot-alerts")?.kind == .toggle(isOn: false))
        #expect(row(sections, "bot-alerts")?.isDisabled == false)
        #expect(row(sections, "allow-notifications")?.title == "Allow notifications")
        #expect(row(sections, "allow-notifications")?.subtitle == "GOAT has not asked for notification permission on this device yet.")
        #expect(row(sections, "open-system-settings") == nil)
        #expect(row(sections, "send-test") == nil)
        #expect(section(sections, "delivery") == nil)
    }

    @Test func checkingAndUnsupportedDisableTheBotSwitch() async {
        let opened = Opened()
        let (checking, _) = notificationsModel(permission: .checking, opened: opened)
        await checking.load()
        #expect(row(checking.sections, "bot-alerts")?.isDisabled == true)
        #expect(row(checking.sections, "allow-notifications") == nil)
        let (unsupported, _) = notificationsModel(permission: .unsupported, opened: Opened())
        await unsupported.load()
        #expect(row(unsupported.sections, "bot-alerts")?.isDisabled == true)
    }

    @Test func deniedPermissionShowsSystemSettingsRow() async {
        let opened = Opened()
        let (model, _) = notificationsModel(permission: .disabled, opened: opened)
        await model.load()
        let settings = row(model.sections, "open-system-settings")
        #expect(settings?.title == "Open system notification settings")
        #expect(settings?.symbol == "gearshape")
        #expect(settings?.subtitle == "Notifications are off in system settings. Enable them there and return here to refresh automatically.")
        #expect(row(model.sections, "allow-notifications") == nil)
        #expect(row(model.sections, "send-test") == nil)
        await model.perform("open-system-settings")
        #expect(opened.systemSettings == 1)
    }

    @Test func enabledPermissionShowsTheTestRow() async {
        let opened = Opened()
        let (model, local) = notificationsModel(permission: .enabled, opened: opened)
        await model.load()
        #expect(row(model.sections, "bot-alerts")?.kind == .toggle(isOn: true))
        #expect(row(model.sections, "send-test")?.title == "Send test notification")
        #expect(row(model.sections, "send-test")?.symbol == "bolt")
        #expect(row(model.sections, "send-test")?.subtitle == nil)
        await model.perform("send-test")
        #expect(local.sends == 1)
        #expect(row(model.sections, "send-test")?.subtitle == "Test notification sent.")
    }

    @Test func savedOffPreferenceKeepsTheSwitchOff() async {
        let opened = Opened()
        let storage = MemoryPreferenceStorage()
        SettingsPreferences(storage: storage).update { $0.goatBotLocalAlerts = false }
        let model = SettingsNotificationsViewModel(
            preferences: SettingsPreferences(storage: storage),
            notifications: ScriptedLocalNotifications(.enabled),
            hostSettings: nil,
            timeZone: { "Asia/Seoul" },
            onOpenSystemSettings: { opened.system() }
        )
        await model.load()
        #expect(row(model.sections, "bot-alerts")?.kind == .toggle(isOn: false))
        #expect(row(model.sections, "send-test") == nil)
    }

    @Test func turningAlertsOffPersistsWithoutRequestingPermission() async {
        let opened = Opened()
        let storage = MemoryPreferenceStorage()
        let (model, local) = notificationsModel(permission: .enabled, storage: storage, opened: opened)
        await model.load()
        await model.perform("bot-alerts")
        #expect(local.requests == 0)
        #expect(row(model.sections, "bot-alerts")?.kind == .toggle(isOn: false))
        #expect(row(model.sections, "send-test") == nil)
        #expect(SettingsPreferences(storage: storage).document.goatBotLocalAlerts == false)
    }

    @Test func grantingPermissionTurnsAlertsOn() async {
        let opened = Opened()
        let storage = MemoryPreferenceStorage()
        SettingsPreferences(storage: storage).update { $0.goatBotLocalAlerts = false }
        let local = ScriptedLocalNotifications(.undetermined)
        local.outcome = .granted
        let model = SettingsNotificationsViewModel(
            preferences: SettingsPreferences(storage: storage),
            notifications: local,
            hostSettings: nil,
            timeZone: { "Asia/Seoul" },
            onOpenSystemSettings: { opened.system() }
        )
        await model.load()
        await model.perform("allow-notifications")
        #expect(local.requests == 1)
        #expect(SettingsPreferences(storage: storage).document.goatBotLocalAlerts == true)
        #expect(row(model.sections, "bot-alerts")?.kind == .toggle(isOn: true))
        #expect(row(model.sections, "allow-notifications") == nil)
        #expect(model.alert == nil)
    }

    @Test func deniedPermissionAlertsWithOpenSettings() async {
        let opened = Opened()
        let storage = MemoryPreferenceStorage()
        let (model, local) = notificationsModel(permission: .undetermined, storage: storage, opened: opened)
        local.outcome = .denied
        await model.load()
        await model.perform("bot-alerts")
        #expect(model.alert?.title == "Notifications disabled")
        #expect(model.alert?.message == "Allow notifications for GOAT in system settings.")
        #expect(model.alert?.cancel == "Cancel")
        #expect(model.alert?.confirm == "Open settings")
        #expect(model.alert?.confirmIsDestructive == false)
        #expect(opened.systemSettings == 0)
        #expect(SettingsPreferences(storage: storage).document.goatBotLocalAlerts == nil)
        model.dismissAlert()
        #expect(model.alert == nil)
        #expect(opened.systemSettings == 0)
        await model.perform("bot-alerts")
        await model.acceptAlert()
        #expect(opened.systemSettings == 1)
        #expect(model.alert == nil)
        #expect(row(model.sections, "open-system-settings") != nil)
    }

    @Test func permissionRequestFailureAlerts() async {
        let opened = Opened()
        let (model, local) = notificationsModel(permission: .undetermined, opened: opened)
        local.outcome = .failed
        await model.load()
        await model.perform("allow-notifications")
        #expect(model.alert?.title == "Notifications unavailable")
        #expect(model.alert?.message == "Could not request notification permission.")
        #expect(model.alert?.confirm == nil)
        #expect(row(model.sections, "allow-notifications") != nil)
    }

    @Test func testNotificationFailureClearsTheSentLabel() async {
        let opened = Opened()
        let (model, local) = notificationsModel(permission: .enabled, opened: opened)
        await model.load()
        await model.perform("send-test")
        local.sendSucceeds = false
        await model.perform("send-test")
        #expect(row(model.sections, "send-test")?.subtitle == nil)
        #expect(model.alert?.title == "Notifications unavailable")
        #expect(model.alert?.message == "Could not send a test notification.")
    }

    @Test func missingHostServiceHidesDelivery() async {
        let opened = Opened()
        let (hidden, _) = notificationsModel(permission: .enabled, opened: opened)
        await hidden.load()
        #expect(section(hidden.sections, "delivery") == nil)
        let host = ScriptedHostNotifications()
        let (unanswered, _) = notificationsModel(permission: .enabled, host: host, opened: Opened())
        await unanswered.load()
        #expect(section(unanswered.sections, "delivery") == nil)
        #expect(section(unanswered.sections, "finished-turns") == nil)
        #expect(section(unanswered.sections, "desktop-grace") == nil)
    }

    @Test func hostSettingsShowQuietHoursTurnsAndGrace() async {
        let opened = Opened()
        let host = ScriptedHostNotifications()
        host.snapshot = HostNotificationSettingsSnapshot(settings: HostNotificationSettings(), canWrite: true)
        let (model, _) = notificationsModel(permission: .enabled, host: host, opened: opened)
        await model.load()
        #expect(section(model.sections, "delivery")?.title == "Delivery & quiet hours")
        #expect(row(model.sections, "quiet-hours")?.title == "Quiet hours")
        #expect(row(model.sections, "quiet-hours")?.symbol == "moon")
        #expect(row(model.sections, "quiet-hours")?.subtitle == "Mute non-urgent alerts during your scheduled quiet window.")
        #expect(row(model.sections, "quiet-hours")?.kind == .toggle(isOn: false))
        #expect(section(model.sections, "delivery")?.rows.map(\.id) == ["quiet-hours", "phone-away"])
        #expect(row(model.sections, "phone-away")?.title == "Only notify my phone when I'm away")
        #expect(row(model.sections, "phone-away")?.subtitle == "Your phone gets alerts even while your computer is on or in use.")
        #expect(row(model.sections, "phone-away")?.symbol == "iphone")
        #expect(row(model.sections, "phone-away")?.kind == .toggle(isOn: false))
        #expect(section(model.sections, "desktop-grace") == nil, "the wait only exists while alerts wait for the person to leave")
        let turns = section(model.sections, "finished-turns")
        #expect(turns?.title == "Finished turns")
        #expect(turns?.rows.map(\.title) == ["Off", "When unfocused", "Long runs only (1m+)", "Always"])
        #expect(row(model.sections, "turn-unfocused")?.kind == .choice(selected: true))
        await model.perform("phone-away")
        #expect(host.updates.last?.phoneOnlyWhenAway == true)
        #expect(row(model.sections, "phone-away")?.subtitle == "Alerts wait while you use your computer and arrive when you step away.")
        let grace = section(model.sections, "desktop-grace")
        #expect(grace?.title == "Wait before sending requests")
        #expect(grace?.rows.map(\.title) == ["Immediate", "15s", "30s", "60s"])
        #expect(row(model.sections, "grace-30")?.kind == .choice(selected: true))
    }

    @Test func enablingQuietHoursSavesTheDeviceTimeZoneAndTheWindows() async throws {
        let opened = Opened()
        let host = ScriptedHostNotifications()
        host.snapshot = HostNotificationSettingsSnapshot(settings: HostNotificationSettings(), canWrite: true)
        let (model, _) = notificationsModel(permission: .enabled, host: host, opened: opened)
        await model.load()
        await model.perform("quiet-hours")
        let saved = try #require(host.updates.last?.quietHours)
        #expect(saved.enabled)
        #expect(saved.start == "22:00")
        #expect(saved.end == "08:00")
        #expect(saved.timezone == "Asia/Seoul")
        #expect(row(model.sections, "quiet-hours")?.subtitle == "22:00 \u{2013} 08:00")
        #expect(section(model.sections, "delivery")?.rows.map(\.id) == [
            "quiet-hours", "quiet-22:00-08:00", "quiet-23:00-07:00", "quiet-21:00-07:00", "quiet-00:00-08:00",
            "needs-you", "phone-away",
        ])
        #expect(row(model.sections, "quiet-22:00-08:00")?.kind == .choice(selected: true))
        #expect(row(model.sections, "quiet-22:00-08:00")?.title == "22:00 \u{2013} 08:00")
        #expect(row(model.sections, "needs-you")?.title == "Needs you bypasses quiet hours")
        #expect(row(model.sections, "needs-you")?.subtitle == "Still alert for approvals, questions, and sign-in codes.")
        #expect(row(model.sections, "needs-you")?.symbol == "exclamationmark.circle")
        #expect(row(model.sections, "needs-you")?.kind == .toggle(isOn: true))
        await model.perform("quiet-23:00-07:00")
        #expect(host.updates.last?.quietHours?.start == "23:00")
        #expect(host.updates.last?.quietHours?.end == "07:00")
        #expect(row(model.sections, "quiet-23:00-07:00")?.kind == .choice(selected: true))
    }

    @Test func failedHostSaveRevertsAndShowsTheComputerMessage() async {
        let opened = Opened()
        let host = ScriptedHostNotifications()
        host.snapshot = HostNotificationSettingsSnapshot(settings: HostNotificationSettings(phoneOnlyWhenAway: true), canWrite: true)
        host.nextUpdate = .failed(message: nil)
        let (model, _) = notificationsModel(permission: .enabled, host: host, opened: opened)
        await model.load()
        await model.perform("turn-always")
        #expect(row(model.sections, "turn-unfocused")?.kind == .choice(selected: true))
        #expect(row(model.sections, "turn-always")?.kind == .choice(selected: false))
        #expect(section(model.sections, "delivery")?.banner == "The computer did not save the setting.")
        host.nextUpdate = .failed(message: "disk full")
        await model.perform("grace-0")
        #expect(row(model.sections, "grace-30")?.kind == .choice(selected: true))
        #expect(section(model.sections, "delivery")?.banner == "disk full")
    }

    @Test func hostSaveKeepsTheSettingsTheComputerReturned() async {
        let opened = Opened()
        let host = ScriptedHostNotifications()
        host.snapshot = HostNotificationSettingsSnapshot(settings: HostNotificationSettings(), canWrite: true)
        var returned = HostNotificationSettings()
        returned.turnCompleteMode = .longOnly
        host.nextUpdate = .saved(returned)
        let (model, _) = notificationsModel(permission: .enabled, host: host, opened: opened)
        await model.load()
        await model.perform("turn-always")
        #expect(row(model.sections, "turn-long_only")?.kind == .choice(selected: true))
        #expect(row(model.sections, "turn-always")?.kind == .choice(selected: false))
    }

    @Test func readOnlyHostDoesNotSave() async {
        let opened = Opened()
        let host = ScriptedHostNotifications()
        host.snapshot = HostNotificationSettingsSnapshot(settings: HostNotificationSettings(), canWrite: false)
        let (model, _) = notificationsModel(permission: .enabled, host: host, opened: opened)
        await model.load()
        #expect(row(model.sections, "quiet-hours")?.isDisabled == true)
        #expect(row(model.sections, "turn-off")?.isDisabled == true)
        await model.perform("phone-away")
        await model.perform("turn-off")
        #expect(host.updates.isEmpty)
        #expect(row(model.sections, "phone-away")?.kind == .toggle(isOn: false))
    }

    @Test func aboutRowsMatchTheAppSectionAndHideUpdateChecks() {
        let opened = Opened()
        let dev = SettingsAboutViewModel(
            build: SettingsAboutBuildInfo(version: "1.2.3", build: "45", bundleIdentifier: "si.goat.goat2.mobile.dev", penChannel: .dev),
            onOpen: { opened.route($0) }
        )
        #expect(section(dev.sections, "app")?.title == "App")
        #expect(dev.sections.flatMap(\.rows).map(\.title) == [
            "Storage on this device", "Diagnostics", "Open source licenses", "Legal", "Report a problem", "Version",
        ])
        #expect(row(dev.sections, "storage")?.symbol == "internaldrive")
        #expect(row(dev.sections, "diagnostics")?.symbol == "stethoscope")
        #expect(row(dev.sections, "licenses")?.symbol == "doc.on.doc")
        #expect(row(dev.sections, "legal")?.symbol == "doc.text")
        #expect(row(dev.sections, "version")?.symbol == "info.circle")
        #expect(row(dev.sections, "version")?.trailing == "1.2.3 (45) \u{00B7} Dev")
        #expect(row(dev.sections, "version")?.kind == .value)
        #expect(dev.sections.flatMap(\.rows).contains { $0.title == "Check for app updates" } == false)
        #expect(dev.sections.flatMap(\.rows).contains { $0.title == "Install app update" } == false)
        dev.perform("storage")
        dev.perform("diagnostics")
        dev.perform("licenses")
        dev.perform("legal")
        #expect(opened.routes == [
            SettingsRouteRequest(.settingsClientStorage),
            SettingsRouteRequest(.settingsDiagnostics),
            SettingsRouteRequest(.settingsOpenSourceLicenses),
            SettingsRouteRequest(.settingsLegal),
        ])
    }

    @Test func versionOmitsAMissingBuildAndAStableChannel() {
        let opened = Opened()
        let stable = SettingsAboutViewModel(
            build: SettingsAboutBuildInfo(version: "1.2.3", build: "45", bundleIdentifier: "si.goat.goat2.native", penChannel: .release),
            onOpen: { opened.route($0) }
        )
        #expect(row(stable.sections, "version")?.trailing == "1.2.3 (45)")
        let noBuild = SettingsAboutViewModel(
            build: SettingsAboutBuildInfo(version: "1.2.3", build: nil, bundleIdentifier: "si.goat.goat2.native", penChannel: .release),
            onOpen: { opened.route($0) }
        )
        #expect(row(noBuild.sections, "version")?.trailing == "1.2.3")
        #expect(row(noBuild.sections, "beta") == nil)
    }

    /// App Store Guideline 2.2: a build people get from the store does not link to a beta.
    @Test func shippingBuildsShowNoBetaBuildsRow() {
        for identity in [GoatAppIdentity.productionCutover, .preview] {
            let opened = Opened()
            let model = SettingsAboutViewModel(
                build: SettingsAboutBuildInfo(
                    version: "2.0.0", build: "8", bundleIdentifier: identity.bundleIdentifier, penChannel: identity.penChannel
                ),
                onOpen: { opened.route($0) }
            )
            #expect(model.sections.flatMap(\.rows).map(\.id) == ["storage", "diagnostics", "licenses", "legal", "report", "version"])
            #expect(!model.sections.flatMap(\.rows).contains { $0.trailing == "TestFlight" })
        }
    }

    @Test func crashLogUnavailableWhenNothingIsAttached() {
        let model = SettingsDiagnosticsViewModel(crashes: nil, streams: nil, copier: MemoryCopier(), version: "1.0.0", build: "1")
        #expect(model.crashTitle == "Crashes")
        #expect(model.crashSection == .unavailable(title: "Crash log unavailable", detail: "The app's crash log could not be read."))
        #expect(model.crashCopyEnabled)
        #expect(model.crashCopyTitle == "Copy crash report")
        #expect(model.showsThreadStreams == false)
        #expect(model.showsStreamCopy == false)
        #expect(model.footer == "Paste the report into a GitHub issue. It contains the app version, redacted crash summary, and native stack trace. Crash summaries can quote app context, so read it over before sharing. The stream report holds only ids, counts, reply lengths and times, never message text, and stays on this device until you paste it.")
    }

    @Test func crashLogLoadingDisablesCopy() {
        let model = SettingsDiagnosticsViewModel(
            crashes: FixedCrashes(CrashLogSnapshot(records: [], startupLog: .kept, recordedLog: true)),
            streams: nil,
            copier: MemoryCopier()
        )
        #expect(model.crashSection == .loading)
        #expect(model.loadingText == "Reading crash log\u{2026}")
        #expect(model.crashCopyEnabled == false)
    }

    @Test func emptyCrashLogUsesTheStartupLogDetail() async {
        let kept = SettingsDiagnosticsViewModel(
            crashes: FixedCrashes(CrashLogSnapshot(records: [], startupLog: .kept, recordedLog: true)),
            streams: nil, copier: MemoryCopier()
        )
        await kept.load()
        #expect(kept.crashSection == .empty(title: "No crashes recorded", detail: "No app crash has been recorded in the last 7 days."))
        let disabled = SettingsDiagnosticsViewModel(
            crashes: FixedCrashes(CrashLogSnapshot(records: [], startupLog: .disabled, recordedLog: true)),
            streams: nil, copier: MemoryCopier()
        )
        await disabled.load()
        #expect(disabled.crashSection == .empty(
            title: "No crashes recorded",
            detail: "No app crash has been recorded in the last 7 days. Launch diagnostics are kept only in App Store and TestFlight builds."
        ))
        let unreadable = SettingsDiagnosticsViewModel(
            crashes: FixedCrashes(CrashLogSnapshot(records: [], startupLog: .unreadable, recordedLog: true)),
            streams: nil, copier: MemoryCopier()
        )
        await unreadable.load()
        #expect(unreadable.crashSection == .empty(
            title: "No crashes recorded",
            detail: "No app crash has been recorded in the last 7 days. The local crash log could not be read."
        ))
        let unavailable = SettingsDiagnosticsViewModel(
            crashes: FixedCrashes(CrashLogSnapshot(records: [], startupLog: .kept, recordedLog: false)),
            streams: nil, copier: MemoryCopier()
        )
        await unavailable.load()
        #expect(unavailable.crashSection == .unavailable(title: "Crash log unavailable", detail: "The app's crash log could not be read."))
    }

    @Test func crashRowsKeepFourFramesAndCopyUsesTheReport() async {
        let record = StartupCrashRecord(
            timestamp: Date(timeIntervalSince1970: 0),
            description: "Boom",
            frames: ["a", "b", "c", "d", "e", "f"],
            detail: "Description: Boom"
        )
        let copier = MemoryCopier()
        let model = SettingsDiagnosticsViewModel(
            crashes: FixedCrashes(CrashLogSnapshot(records: [record], startupLog: .kept, recordedLog: true)),
            streams: nil, copier: copier, version: "1.2.3", build: "9"
        )
        await model.load()
        let rows: [SettingsCrashRow]
        if case .records(let found) = model.crashSection { rows = found } else { rows = [] }
        #expect(rows.count == 1)
        #expect(rows.first?.message == "Boom")
        #expect(rows.first?.frames == ["a", "b", "c", "d"])
        let expected = CrashReportText.format(records: [record], version: "1.2.3", build: "9")
        #expect(expected == "GOAT 1.2.3 (9)\n\n--- 1970-01-01T00:00:00.000Z ---\nDescription: Boom")
        #expect(CrashReportText.format(records: [], version: "1.2.3", build: "9") == "GOAT 1.2.3 (9)\nNo startup crashes recorded.")
        await model.perform("copy-crash")
        #expect(copier.text == expected)
        #expect(model.crashCopyTitle == "Copied")
        #expect(model.crashCopySymbol == "checkmark")
        copier.ok = false
        let failed = SettingsDiagnosticsViewModel(
            crashes: FixedCrashes(CrashLogSnapshot(records: [], startupLog: .kept, recordedLog: true)),
            streams: nil, copier: copier, version: "1.2.3", build: "9"
        )
        await failed.load()
        await failed.perform("copy-crash")
        #expect(failed.crashCopyTitle == "Copy crash report")
        #expect(failed.crashCopySymbol == "doc.on.doc")
    }

    @Test func threadStreamsStayHiddenWithoutASourceAndCopyWhenPresent() async {
        let copier = MemoryCopier()
        let streams = FixedStreams(report: "thread-1 count=1", rows: [])
        let model = SettingsDiagnosticsViewModel(
            crashes: nil, streams: streams, copier: copier, version: "1.0.0", build: "1",
            copiedAt: { Date(timeIntervalSince1970: 0) }
        )
        #expect(model.showsThreadStreams)
        #expect(model.threadStreamTitle == "Thread streams")
        #expect(model.threadStreamLines.isEmpty)
        #expect(model.threadStreamEmptyText == "Open a thread to see how its live updates arrive.")
        #expect(model.showsStreamCopy)
        await model.perform("copy-stream")
        #expect(copier.text == "GOAT 1.0.0 (1), copied 1970-01-01T00:00:00.000Z\n\nthread-1 count=1")
        #expect(model.streamCopyTitle == "Copied")
        let hidden = SettingsDiagnosticsViewModel(crashes: nil, streams: nil, copier: MemoryCopier())
        #expect(hidden.showsThreadStreams == false)
        #expect(hidden.showsStreamCopy == false)
    }
}

/// Opt-in headless pictures of the notification settings. Skips unless GOAT_SNAPSHOT_DIR is set.
@MainActor
final class SettingsNotificationsSnapshotTests: XCTestCase {
    func testWriteSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write snapshots")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        for (name, away) in [("always", false), ("when-away", true)] {
            for scheme in [ColorScheme.light, .dark] {
                let host = ScriptedHostNotifications()
                host.snapshot = HostNotificationSettingsSnapshot(settings: HostNotificationSettings(phoneOnlyWhenAway: away), canWrite: true)
                let (model, _) = notificationsModel(permission: .enabled, host: host, opened: Opened())
                await model.load()
                let palette = GoatColorPalette.resolved(for: scheme)
                let page = NavigationStack { SettingsNotificationsPage(model: model) }
                    .environment(\.goatPalette, palette).environment(\.locale, Locale(identifier: "ko")).tint(palette.focus.color)
                let controller = UIHostingController(rootView: page)
                controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
                let size = CGSize(width: 402, height: 1700)
                let window = UIWindow(frame: CGRect(origin: .zero, size: size))
                window.rootViewController = controller
                window.makeKeyAndVisible()
                controller.view.frame = window.bounds
                controller.view.layoutIfNeeded()
                // discipline-allow: test-fixed-sleep layout settles before a headless render; no child process or deadline
                try? await Task.sleep(for: .milliseconds(600))
                let format = UIGraphicsImageRendererFormat()
                format.scale = 2
                format.opaque = true
                let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
                    controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
                }
                let suffix = scheme == .dark ? "dark" : "light"
                try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent("headless-ios-notification-settings-\(name)-\(suffix).png"))
                window.isHidden = true
            }
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit")
        #endif
    }
}
