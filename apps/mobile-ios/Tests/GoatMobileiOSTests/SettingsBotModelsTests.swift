import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings GOAT Bot models")
struct SettingsBotModelsTests {
    @Test func crossProviderBackupRequiresConsent() async {
        var saved: [SettingsBotFallback] = []
        let primary = SettingsBotModelChoice(instanceID: "one", model: "main", label: "Main", providerLabel: "One")
        let backup = SettingsBotModelChoice(instanceID: "two", model: "backup", label: "Backup", providerLabel: "Two")
        let model = SettingsBotModelsModel(
            load: { .init(environmentID: "home", botID: "main", connected: true, writable: true,
                          selected: primary, choices: [primary, backup], backupsSupported: true, fallbacks: []) },
            saveFallbacks: { _, _, items in saved = items }
        )
        await model.refresh()
        await model.addBackup(backup, consented: false)
        #expect(saved.isEmpty)
        await model.addBackup(backup, consented: true)
        #expect(saved.isEmpty)
        await model.addBackup(backup, consented: true, consentFrom: primary)
        #expect(saved.count == 1)
        #expect(saved.first?.consent?.fromProvider == "one")
        #expect(saved.first?.consent?.scope == "bot_fallback")
    }

    @Test func sameProviderBackupNeedsNoConsent() async {
        var saved: [SettingsBotFallback] = []
        let primary = SettingsBotModelChoice(instanceID: "one", model: "main", label: "Main", providerLabel: "One")
        let backup = SettingsBotModelChoice(instanceID: "one", model: "other", label: "Other", providerLabel: "One")
        let model = SettingsBotModelsModel(
            load: { .init(environmentID: "home", botID: "main", connected: true, writable: true,
                          selected: primary, choices: [primary, backup], backupsSupported: true, fallbacks: []) },
            saveFallbacks: { _, _, items in saved = items }
        )
        await model.refresh()
        await model.addBackup(backup, consented: false)
        #expect(saved.count == 1)
        #expect(saved.first?.consent == nil)
    }

    @Test func messageRoutingAndWorkerPlacementAreSavedSeparately() async {
        var updates: [SettingsBotRoutingUpdate] = []
        let selected = SettingsBotModelChoice(instanceID: "one", model: "main", label: "Main", providerLabel: "One")
        let model = SettingsBotModelsModel(
            load: { .init(environmentID: "home", botID: "main", connected: true, writable: true,
                          selected: selected, choices: [selected], backupsSupported: true, fallbacks: [],
                          sessionRouting: "session", autoPlacement: false, settingsWritable: true) },
            saveFallbacks: { _, _, _ in }, saveRouting: { _, update in updates.append(update) }
        )
        await model.refresh()
        await model.setSessionRouting(false)
        await model.setAutoPlacement(true)
        #expect(updates == [.sessionRouting("reception"), .autoPlacement(true)])
    }

    @Test func failedReadHidesPreviouslyLoadedModelSettings() async {
        final class Reader { var fail = false }
        let reader = Reader()
        let selected = SettingsBotModelChoice(instanceID: "one", model: "main", label: "Main", providerLabel: "One")
        let model = SettingsBotModelsModel(load: {
            if reader.fail { throw GoatCoreError.coreBindingNotAttached(operation: "read") }
            return .init(environmentID: "home", botID: "main", connected: true, writable: true,
                         selected: selected, choices: [selected], backupsSupported: true, fallbacks: [])
        }, saveFallbacks: { _, _, _ in })
        await model.refresh()
        reader.fail = true
        await model.refresh()
        #expect(model.snapshot == nil)
        #expect(model.error != nil)
    }

    @Test func offlineModelReadKeepsValuesButBlocksWrites() async {
        final class Reader { var offline = false }
        let reader = Reader()
        var calls = 0
        let selected = SettingsBotModelChoice(instanceID: "one", model: "main", label: "Main", providerLabel: "One")
        let backup = SettingsBotModelChoice(instanceID: "one", model: "other", label: "Other", providerLabel: "One")
        let model = SettingsBotModelsModel(load: {
            if reader.offline { throw GoatCoreError.environmentOffline(environmentID: "home") }
            return .init(environmentID: "home", botID: "main", connected: true, writable: true,
                         selected: selected, choices: [selected, backup], backupsSupported: true, fallbacks: [])
        }, saveFallbacks: { _, _, _ in calls += 1 })
        await model.refresh()
        reader.offline = true
        await model.refresh()
        #expect(model.snapshot?.selected == selected)
        #expect(model.snapshot?.connected == false)
        await model.addBackup(backup, consented: false)
        #expect(calls == 0)
    }

    @Test func modelPermissionDoesNotImplySettingsPermission() async {
        var writes = 0
        let choice = SettingsBotModelChoice(instanceID: "one", model: "main", label: "Main", providerLabel: "One")
        let model = SettingsBotModelsModel(load: {
            .init(environmentID: "home", botID: "main", connected: true, writable: true,
                  selected: choice, choices: [choice], backupsSupported: false, fallbacks: [], sessionRouting: "session")
        }, saveFallbacks: { _, _, _ in }, saveRouting: { _, _ in writes += 1 })
        await model.refresh()
        await model.setSessionRouting(false)
        #expect(writes == 0)
    }

    @Test func rejectsFullListAndStaleCrossProviderConsent() async {
        var writes = 0
        let main = SettingsBotModelChoice(instanceID: "one", model: "main", label: "Main", providerLabel: "One")
        let other = SettingsBotModelChoice(instanceID: "two", model: "other", label: "Other", providerLabel: "Two")
        let third = SettingsBotModelChoice(instanceID: "one", model: "third", label: "Third", providerLabel: "One")
        let invalid = SettingsBotFallback(selection: other, consent: .init(fromProvider: "old", selection: other,
                                                                          consentedAt: Date(), scope: "bot_fallback"))
        let model = SettingsBotModelsModel(load: {
            .init(environmentID: "home", botID: "main", connected: true, writable: true,
                  selected: main, choices: [main, other, third], backupsSupported: true, fallbacks: [invalid])
        }, saveFallbacks: { _, _, _ in writes += 1 })
        await model.refresh()
        await model.addBackup(third, consented: false)
        #expect(writes == 0)
        #expect(model.error != nil)

        let full = SettingsBotModelsModel(load: {
            .init(environmentID: "home", botID: "main", connected: true, writable: true,
                  selected: main, choices: [main, third], backupsSupported: true,
                  fallbacks: [invalid, invalid, invalid, invalid])
        }, saveFallbacks: { _, _, _ in writes += 1 })
        await full.refresh()
        await full.addBackup(third, consented: false)
        #expect(writes == 0)
    }

    @Test func consentCannotBeReusedAfterThePrimaryModelChanges() async {
        final class Reader { var changed = false }
        let reader = Reader()
        var writes = 0
        let original = SettingsBotModelChoice(instanceID: "one", model: "main", label: "Main", providerLabel: "One")
        let current = SettingsBotModelChoice(instanceID: "three", model: "new", label: "New", providerLabel: "Three")
        let backup = SettingsBotModelChoice(instanceID: "two", model: "backup", label: "Backup", providerLabel: "Two")
        let model = SettingsBotModelsModel(load: {
            .init(environmentID: "home", botID: "main", connected: true, writable: true,
                  selected: reader.changed ? current : original, choices: [original, current, backup],
                  backupsSupported: true, fallbacks: [])
        }, saveFallbacks: { _, _, _ in writes += 1 })
        await model.refresh()
        reader.changed = true
        await model.refresh()
        await model.addBackup(backup, consented: true, consentFrom: original)
        #expect(writes == 0)
    }
}
