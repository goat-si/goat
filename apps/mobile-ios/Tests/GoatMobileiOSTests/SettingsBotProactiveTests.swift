import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings proactive bot")
struct SettingsBotProactiveTests {
    @Test func invalidTimeIsRejectedAndValidTimeIsSaved() async {
        var saved: [String] = []
        let model = SettingsBotProactiveModel(
            load: { .preview(environmentID: "home") },
            save: { _, settings in saved.append(settings.morningBriefingTime) }
        )
        await model.refresh()
        await model.saveTime("24:00")
        #expect(saved.isEmpty)
        #expect(model.error != nil)
        await model.saveTime("08:30")
        #expect(saved == ["08:30"])
    }

    @Test func offlineSettingsCannotBeChanged() async {
        var writes = 0
        let model = SettingsBotProactiveModel(
            load: { .preview(environmentID: "home", connected: false) },
            save: { _, _ in writes += 1 }
        )
        await model.refresh()
        await model.saveTime("08:30")
        #expect(writes == 0)
    }

    @Test func fieldsTheHostLeftOutTakeTheHostDefaults() {
        let settings = LiveGoatCoreClientBotSettingsStore.parseProactiveSettings([:])
        #expect(settings.enabled)
        #expect(settings.sources.threadsEnabled)
        #expect(settings.sources.githubEnabled)
        #expect(!settings.sources.slackEnabled)
        #expect(!settings.sources.discordEnabled)
        let off = LiveGoatCoreClientBotSettingsStore.parseProactiveSettings(["enabled": false])
        #expect(!off.enabled)
    }

    @Test(arguments: ["card_only", "chat_and_card", "a_later_mode"])
    func deliveryModeSurvivesARoundTrip(mode: String) {
        var settings = LiveGoatCoreClientBotSettingsStore.parseProactiveSettings(["deliveryMode": mode])
        settings.enabled = false
        let encoded = LiveGoatCoreClientBotSettingsStore.encodeProactiveSettings(settings)
        #expect(encoded["deliveryMode"] as? String == mode)
    }

    @Test func absentDeliveryModeStaysAbsent() {
        let settings = LiveGoatCoreClientBotSettingsStore.parseProactiveSettings([:])
        #expect(LiveGoatCoreClientBotSettingsStore.encodeProactiveSettings(settings)["deliveryMode"] == nil)
    }

    @Test func unloadedSettingsCannotBeChanged() async {
        var writes = 0
        let sample = SettingsBotProactiveSnapshot.preview(environmentID: "home")
        let unloaded = SettingsBotProactiveSnapshot(environmentID: "home", computer: sample.computer, connected: true,
            canWrite: true, canOperate: true, discordTokenConfigured: false, settings: sample.settings, audit: [],
            settingsLoaded: false)
        let model = SettingsBotProactiveModel(load: { unloaded }, save: { _, _ in writes += 1 })
        await model.refresh()
        await model.update { $0.enabled = true }
        await model.saveTime("08:30")
        #expect(writes == 0)
    }

    @Test func failedSaveReportsErrorAndLeavesLoadedValues() async {
        let model = SettingsBotProactiveModel(
            load: { .preview(environmentID: "home") },
            save: { _, _ in throw GoatCoreError.coreBindingNotAttached(operation: "save") }
        )
        await model.refresh()
        await model.update { $0.enabled = false }
        #expect(model.snapshot?.settings.enabled == true)
        #expect(model.error != nil)
        #expect(!model.busy)
    }

    @Test func tokenFailureIsReportedWithoutClaimingSuccess() async {
        let model = SettingsBotProactiveModel(
            load: { .preview(environmentID: "home") }, save: { _, _ in },
            token: { _, _ in throw GoatCoreError.coreBindingNotAttached(operation: "token") }
        )
        await model.refresh()
        let saved = await model.setToken("sample")
        #expect(!saved)
        #expect(model.error != nil)
    }

    @Test func claimedHomeWinsProactiveTargetAndUnknownClaimDoesNotFallback() {
        let target = SettingsBotHomeTarget(id: "home", label: "Studio", connected: true,
            supportsHome: true, supportsBot: true, writable: true)
        let home = SettingsBotHomeSnapshot(supported: true, homeID: "home", targets: [target],
            resolutionKnown: true, proactiveEnvironmentID: "other")
        #expect(home.resolvedProactiveTargetID == "home")
        let unresolved = SettingsBotHomeSnapshot(supported: true, homeID: "missing", targets: [target],
            resolutionKnown: true, proactiveEnvironmentID: "other")
        #expect(unresolved.resolvedProactiveTargetID == nil)
        let older = SettingsBotHomeSnapshot(supported: false, homeID: nil, targets: [target],
            resolutionKnown: true, proactiveEnvironmentID: "other")
        #expect(older.resolvedProactiveTargetID == "other")
    }

    @Test func failedReadDisablesPreviouslyLoadedProactiveSettings() async {
        final class Reader { var fail = false }
        let reader = Reader()
        var writes = 0
        let model = SettingsBotProactiveModel(load: {
            if reader.fail { throw GoatCoreError.coreBindingNotAttached(operation: "read") }
            return .preview(environmentID: "home")
        }, save: { _, _ in writes += 1 })
        await model.refresh()
        reader.fail = true
        await model.refresh()
        await model.update { $0.enabled = false }
        #expect(model.snapshot == nil)
        #expect(writes == 0)
        #expect(model.error != nil)
    }

    @Test func runAndUnmuteUseOperatingPermissionAndTarget() async {
        var calls: [String] = []
        let model = SettingsBotProactiveModel(
            load: { .preview(environmentID: "home") }, save: { _, _ in },
            run: { environment in calls.append("run:\(environment)"); return "Done" },
            unmute: { environment, kind, source in calls.append("unmute:\(environment):\(kind):\(source)") }
        )
        await model.refresh()
        await model.runNow()
        await model.unmuteSource(kind: "github", sourceID: "repo")
        #expect(calls == ["run:home", "unmute:home:github:repo"])
    }

    @Test func sourceChangeKeepsOtherHostSettings() async {
        var saved: SettingsBotProactiveSettings?
        let model = SettingsBotProactiveModel(load: { .preview(environmentID: "home") },
            save: { _, settings in saved = settings })
        await model.refresh()
        await model.update { $0.sources.slackEnabled = true }
        #expect(saved?.sources.slackEnabled == true)
        #expect(saved?.sources.threadsEnabled == true)
        #expect(saved?.morningBriefingTime == "08:30")
    }
}
