import Foundation
import Testing
@testable import GoatMobileiOSCore

// Settings > Notifications after RN goat2 #6446 (1d97969a768): the GOAT Bot lock-screen privacy switch
// (GoatBotLocalNotificationsSettings.tsx:165,219-226) and "Alerts from agents" (:57-148), plus the host save path
// that reads the computer's current agent scope first (HostNotificationSettingsSection.tsx:102-139).

@MainActor
private final class AllowedNotifications: LocalNotificationControlling {
    var permission: SettingsNotificationPermission
    init(_ permission: SettingsNotificationPermission = .enabled) { self.permission = permission }
    func currentPermission() async -> SettingsNotificationPermission { permission }
    func requestPermission() async -> LocalNotificationRequestOutcome { .granted }
    func sendTestNotification() async -> Bool { true }
}

/// A computer that answers reads from a queue (the last answer repeats) and records every call in order.
@MainActor
private final class RecordingHost: HostNotificationSettingsServing {
    var reads: [HostNotificationSettingsSnapshot?]
    var updateResult: (HostNotificationSettings) -> HostNotificationSettingsUpdate = { .saved($0) }
    private(set) var calls: [String] = []
    private(set) var updates: [HostNotificationSettings] = []
    init(_ reads: [HostNotificationSettingsSnapshot?]) { self.reads = reads }
    func read() async -> HostNotificationSettingsSnapshot? {
        calls.append("read")
        return reads.count > 1 ? reads.removeFirst() : reads.first ?? nil
    }
    func update(_ settings: HostNotificationSettings) async -> HostNotificationSettingsUpdate {
        calls.append("update")
        updates.append(settings)
        return updateResult(settings)
    }
}

private func snapshot(_ scope: AgentNotificationScope?, canWrite: Bool = true, away: Bool = true) -> HostNotificationSettingsSnapshot {
    var settings = HostNotificationSettings(phoneOnlyWhenAway: away)
    settings.agentScope = scope
    return HostNotificationSettingsSnapshot(settings: settings, canWrite: canWrite)
}

@MainActor
@Suite("Settings notifications after RN #6446")
struct SettingsNotificationsAgentScopeTests {
    private func model(_ host: RecordingHost?, preferences: SettingsPreferences = SettingsPreferences(storage: MemoryPreferenceStorage()),
                       permission: SettingsNotificationPermission = .enabled) -> SettingsNotificationsViewModel {
        SettingsNotificationsViewModel(preferences: preferences, notifications: AllowedNotifications(permission),
                                       hostSettings: host, onOpenSystemSettings: {})
    }

    // R13-02: absent, invalid or anything but "full" is "safe_generic"; the document keeps the RN key.
    @Test func lockScreenPreviewFailsClosed() throws {
        #expect(SettingsPreferenceDocument().resolvedGoatBotLockScreenPreview == .safeGeneric)
        let invalid = SettingsPreferenceDocument(jsonObject: ["goatBotLockScreenPreview": "everything"])
        #expect(invalid.goatBotLockScreenPreview == nil)
        #expect(invalid.resolvedGoatBotLockScreenPreview == .safeGeneric)
        let full = SettingsPreferenceDocument(jsonObject: ["goatBotLockScreenPreview": "full"])
        #expect(full.resolvedGoatBotLockScreenPreview == .full)
        let storage = MemoryPreferenceStorage()
        SettingsPreferences(storage: storage).update { $0.goatBotLockScreenPreview = .full }
        let saved = try #require(storage.loadData())
        let object = try #require(try JSONSerialization.jsonObject(with: saved) as? [String: Any])
        #expect(object["goatBotLockScreenPreview"] as? String == "full")
    }

    // R13-01: second GOAT Bot row, on by default, shown whatever the permission is, and it writes the preference.
    @Test func lockScreenSwitchIsTheSecondGoatBotRowAndWritesThePreference() async throws {
        let preferences = SettingsPreferences(storage: MemoryPreferenceStorage())
        let view = model(nil, preferences: preferences, permission: .disabled)
        await view.load()
        let bot = try #require(view.sections.first { $0.id == "goat-bot" })
        let row = try #require(bot.rows.dropFirst().first)
        #expect(row.id == "lock-screen-privacy")
        #expect(row.symbol == "eye.slash")
        #expect(row.title == "Hide message content on lock screen")
        #expect(row.subtitle == "Alerts on this device show only GOAT and the kind of update. Turn off to show thread names and message previews.")
        #expect(row.kind == .toggle(isOn: true))
        #expect(!row.isDisabled)
        await view.perform("lock-screen-privacy")
        #expect(preferences.document.goatBotLockScreenPreview == .full)
        await view.perform("lock-screen-privacy")
        #expect(preferences.document.goatBotLockScreenPreview == .safeGeneric)
    }

    // R13-03: below GOAT Bot, above Delivery & quiet hours, only after the computer answers; the host default is all agents.
    @Test func agentAlertsSectionFollowsTheComputer() async throws {
        let hidden = model(RecordingHost([nil]))
        await hidden.load()
        #expect(!hidden.sections.contains { $0.id == "agent-alerts" })

        let view = model(RecordingHost([snapshot(nil, canWrite: false)]))
        await view.load()
        #expect(view.sections.map(\.id).prefix(3) == ["goat-bot", "agent-alerts", "delivery"])
        let section = try #require(view.sections.first { $0.id == "agent-alerts" })
        #expect(section.title == "Alerts from agents")
        #expect(section.rows.map(\.title) == ["All agents", "Only my agents"])
        #expect(section.rows.map(\.subtitle) == ["Your threads, your bots and agents others share with you.", "Only your own threads and your own bots."])
        #expect(section.rows.map(\.kind) == [.choice(selected: true), .choice(selected: false)])
        #expect(section.rows.allSatisfy { $0.isDisabled }, "a read-only computer disables both choices")
    }

    // R13-04: get, update with the fresh settings and the new scope, then read back.
    @Test func choosingAScopeReadsUpdatesAndReadsBack() async throws {
        let host = RecordingHost([snapshot(nil), snapshot(nil, away: false), snapshot(.ownedAgentsOnly)])
        let view = model(host)
        await view.load()
        await view.perform("agent-scope-owned_agents_only")
        #expect(host.calls == ["read", "read", "update", "read"])
        #expect(host.updates.first?.agentScope == .ownedAgentsOnly)
        #expect(host.updates.first?.phoneOnlyWhenAway == false, "the update carries the computer's current settings")
        let section = try #require(view.sections.first { $0.id == "agent-alerts" })
        #expect(section.rows.map(\.kind) == [.choice(selected: false), .choice(selected: true)])
        #expect(section.banner == nil)
    }

    @Test func anOlderComputerThatDropsTheKeyRevertsWithTheUpdateMessage() async throws {
        let host = RecordingHost([snapshot(nil), snapshot(nil), snapshot(nil)])
        let view = model(host)
        await view.load()
        await view.perform("agent-scope-owned_agents_only")
        let section = try #require(view.sections.first { $0.id == "agent-alerts" })
        #expect(section.rows.map(\.kind) == [.choice(selected: true), .choice(selected: false)])
        #expect(section.banner == "Update this computer to choose which agents alert you.")
    }

    @Test func aFailedGetBeforeTheScopeWriteSendsNothing() async throws {
        let host = RecordingHost([snapshot(nil), nil])
        let view = model(host)
        await view.load()
        await view.perform("agent-scope-owned_agents_only")
        #expect(host.calls == ["read", "read"])
        let section = try #require(view.sections.first { $0.id == "agent-alerts" })
        #expect(section.rows.map(\.kind) == [.choice(selected: true), .choice(selected: false)])
        #expect(section.banner == "The computer did not save the setting.")
    }

    @Test func aRefusedScopeWriteShowsTheComputerMessage() async throws {
        let host = RecordingHost([snapshot(nil)])
        host.updateResult = { _ in .failed(message: "Not allowed") }
        let view = model(host)
        await view.load()
        await view.perform("agent-scope-owned_agents_only")
        #expect(host.calls == ["read", "read", "update"])
        let section = try #require(view.sections.first { $0.id == "agent-alerts" })
        #expect(section.rows.map(\.kind) == [.choice(selected: true), .choice(selected: false)])
        #expect(section.banner == "Not allowed")
    }

    // R13-05: another setting reads first, keeps the computer's scope and never widens it.
    @Test func savingAnotherSettingKeepsTheComputersScope() async {
        let host = RecordingHost([snapshot(nil), snapshot(.ownedAgentsOnly)])
        let view = model(host)
        await view.load()
        await view.perform("phone-away")
        #expect(host.calls == ["read", "read", "update"])
        #expect(host.updates.first?.agentScope == .ownedAgentsOnly)
        #expect(host.updates.first?.phoneOnlyWhenAway == false)
    }

    @Test func savingAnotherSettingAfterAFailedGetRevertsWithoutUpdating() async throws {
        let host = RecordingHost([snapshot(nil), nil])
        let view = model(host)
        await view.load()
        await view.perform("phone-away")
        #expect(host.calls == ["read", "read"])
        let delivery = try #require(view.sections.first { $0.id == "delivery" })
        #expect(delivery.banner == "The computer did not save the setting.")
        #expect(delivery.rows.first { $0.id == "phone-away" }?.kind == .toggle(isOn: true))
    }
}
