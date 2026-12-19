import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Pass-10 P2 rows for the GOAT Bot and Channels settings pages, checked against the RN source lines named per test.
@MainActor
@Suite("Settings pass-10 rows")
struct SettingsPass10RowsTests {
    /// P10T2-08. MobileBotChannelsParts.tsx:361-371, 386-390; MobileBotChannelsByobParts.tsx:436-442.
    @Test func channelLabelsMatchRN() {
        #expect(SettingsChannelPresentation.linkedAccounts(1) == "1 linked account")
        #expect(SettingsChannelPresentation.linkedAccounts(0) == "0 linked accounts")
        #expect(SettingsChannelPresentation.linkedAccounts(3) == "3 linked accounts")
        #expect(SettingsChannelPresentation.copyLinkLabel(command: "/link XYZ") == "Copy \"/link XYZ\"")
        #expect(SettingsChannelPresentation.openTelegramLabel == "Open in Telegram")
        #expect(SettingsChannelPresentation.customBotSaveLabel(editing: false, saving: false) == "Add custom bot")
        #expect(SettingsChannelPresentation.customBotSaveLabel(editing: true, saving: false) == "Update bot token")
        #expect(SettingsChannelPresentation.customBotSaveLabel(editing: true, saving: true) == "Saving...")
    }

    /// P10T2-11. SettingsGoatBotRouteScreen.tsx:369-390: the Profile row is always drawn; its value says why it is inert.
    @Test func profileRowValueFollowsRN() {
        let main = SettingsBotProfile(id: "main", name: "GOAT Bot", isMain: true, archived: false)
        func snapshot(connected: Bool = true, writable: Bool = true, bots: [SettingsBotProfile]) -> SettingsBotProfileSnapshot {
            .init(environmentID: "home", connected: connected, writable: writable, supportsProfileEditing: true, bots: bots)
        }
        #expect(SettingsBotProfileRow.value(snapshot: nil, loadFailed: true) == "Couldn't load")
        #expect(SettingsBotProfileRow.value(snapshot: nil, loadFailed: false) == "Loading…")
        #expect(SettingsBotProfileRow.value(snapshot: snapshot(connected: false, bots: []), loadFailed: false) == "Offline")
        #expect(SettingsBotProfileRow.value(snapshot: snapshot(bots: []), loadFailed: false) == "Not started yet")
        #expect(SettingsBotProfileRow.value(snapshot: snapshot(writable: false, bots: [main]), loadFailed: false) == "Permission required")
        #expect(SettingsBotProfileRow.value(snapshot: snapshot(bots: [main]), loadFailed: false) == "Edit")
    }

    /// P10T2-12. MobileBackupModelsSection.tsx:144-162.
    @Test func backupRowsCarryOrderProviderAndCrossProviderNote() {
        let primary = SettingsBotModelChoice(instanceID: "one", model: "main", label: "Main", providerLabel: "One")
        let same = SettingsBotFallback(selection: .init(instanceID: "one", model: "other", label: "Other", providerLabel: "One"))
        let cross = SettingsBotFallback(selection: .init(instanceID: "two", model: "backup", label: "Backup", providerLabel: "Two"))
        #expect(SettingsBotBackupRow(index: 0, fallback: same, selected: primary).title == "1. Other")
        #expect(SettingsBotBackupRow(index: 0, fallback: same, selected: primary).subtitle == "One · Remove")
        #expect(SettingsBotBackupRow(index: 1, fallback: cross, selected: primary).title == "2. Backup")
        #expect(SettingsBotBackupRow(index: 1, fallback: cross, selected: primary).subtitle == "Two · another provider · Remove")
    }

    private func profileModel(save: @escaping @MainActor () throws -> Void = {}) -> SettingsBotProfileModel {
        SettingsBotProfileModel(
            load: { .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false)
            ]) },
            rename: { _, _, _ in },
            saveProfile: { _, _, _ in try save() }
        )
    }

    /// P10T2-13. An earlier photo error must not keep the edit sheet open: Save with nothing changed closes it.
    @Test func unchangedSaveAfterAPhotoErrorClosesTheSheet() async {
        var saves = 0
        let model = profileModel { saves += 1 }
        await model.refresh()
        model.photoReadFailed()
        #expect(await model.submitProfile(botID: "main", update: nil))
        #expect(model.error == nil)
        #expect(saves == 0)
    }

    /// P10T2-13. A save that goes through clears the earlier photo error, so the sheet closes.
    @Test func successfulSaveAfterAPhotoErrorClosesTheSheet() async {
        let model = profileModel()
        await model.refresh()
        model.photoReadFailed()
        let update = SettingsBotProfileUpdate(name: "Helper", avatarImageURL: nil, colorChanged: false, color: nil)
        #expect(await model.submitProfile(botID: "main", update: update))
        #expect(model.error == nil)
    }

    /// A failed save keeps the sheet open with the error.
    @Test func failedSaveKeepsTheSheetOpen() async {
        let model = profileModel { throw GoatCoreError.rpcFailure(message: "No") }
        await model.refresh()
        let update = SettingsBotProfileUpdate(name: "Helper", avatarImageURL: nil, colorChanged: false, color: nil)
        #expect(await model.submitProfile(botID: "main", update: update) == false)
        #expect(model.error != nil)
    }
}
