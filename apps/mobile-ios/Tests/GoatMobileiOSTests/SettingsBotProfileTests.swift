import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings GOAT Bot profile")
struct SettingsBotProfileTests {
    private final class IsolationPermissions {
        var supported = false
        var writable = true
    }
    @Test func nameSaveCallsClientAndRefreshes() async {
        var names: [String] = []
        let model = SettingsBotProfileModel(
            load: { .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false)
            ]) },
            rename: { _, _, name in names.append(name) }
        )
        await model.refresh()
        await model.saveName(botID: "main", name: "Helper")
        #expect(names == ["Helper"])
        #expect(model.error == nil)
    }

    @Test func offlineAndBlankNamesDoNotSave() async {
        var calls = 0
        let model = SettingsBotProfileModel(
            load: { .init(environmentID: "home", connected: false, writable: true, supportsProfileEditing: true, bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false)
            ]) },
            rename: { _, _, _ in calls += 1 }
        )
        await model.refresh()
        await model.saveName(botID: "main", name: "Helper")
        await model.saveName(botID: "main", name: "  ")
        #expect(calls == 0)
    }

    @Test func failedSaveSurfacesErrorAndKeepsLoadedName() async {
        let model = SettingsBotProfileModel(
            load: { .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false)
            ]) },
            rename: { _, _, _ in throw GoatCoreError.coreBindingNotAttached(operation: "rename") }
        )
        await model.refresh()
        await model.saveName(botID: "main", name: "Helper")
        #expect(model.error != nil)
        #expect(model.snapshot?.bots.first?.name == "GOAT Bot")
        #expect(!model.busy)
    }

    @Test func memberArchiveNeedsConfirmationAndRestoreDoesNot() async {
        var actions: [String] = []
        let model = SettingsBotProfileModel(
            load: { .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, canManage: true, bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false),
                .init(id: "member", name: "Member", isMain: false, archived: false),
                .init(id: "old", name: "Old", isMain: false, archived: true)
            ]) }, rename: { _, _, _ in },
            setArchived: { _, id, value in actions.append("\(id):\(value)") }
        )
        await model.refresh()
        await model.setArchived(botID: "member", archived: true, confirmed: false)
        #expect(actions.isEmpty)
        await model.setArchived(botID: "member", archived: true, confirmed: true)
        await model.setArchived(botID: "old", archived: false, confirmed: false)
        await model.setArchived(botID: "main", archived: true, confirmed: true)
        #expect(actions == ["member:true", "old:false"])
    }

    @Test func memoryResetRequiresConfirmationAndOnlyTargetsActiveBots() async {
        var resets: [String] = []
        let model = SettingsBotProfileModel(
            load: { .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false),
                .init(id: "old", name: "Old", isMain: false, archived: true)
            ]) }, rename: { _, _, _ in }, resetMemory: { _, id in resets.append(id) }
        )
        await model.refresh()
        await model.resetMemory(botID: "main", confirmed: false)
        await model.resetMemory(botID: "old", confirmed: true)
        #expect(resets.isEmpty)
        await model.resetMemory(botID: "main", confirmed: true)
        #expect(resets == ["main"])
    }

    @Test func sessionResetUsesTheBotsSessionThread() async {
        var threads: [String] = []
        let model = SettingsBotProfileModel(
            load: { .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false, sessionThreadID: "thread-1")
            ]) }, rename: { _, _, _ in }, resetSession: { _, thread in threads.append(thread) }
        )
        await model.refresh()
        await model.resetSession(botID: "main")
        #expect(threads == ["thread-1"])
    }

    @Test func memoryIsolationRequiresCapabilityAndEditPermission() async {
        var changes: [Bool] = []
        let permissions = IsolationPermissions()
        let model = SettingsBotProfileModel(
            load: { .init(environmentID: "home", connected: true, writable: permissions.writable, supportsProfileEditing: true, supportsMemoryIsolation: permissions.supported, bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false)
            ]) }, rename: { _, _, _ in }, setMemoryIsolation: { _, _, value in changes.append(value) }
        )
        await model.refresh()
        await model.setMemoryIsolation(botID: "main", excluded: true)
        permissions.supported = true; permissions.writable = false
        await model.refresh()
        await model.setMemoryIsolation(botID: "main", excluded: true)
        #expect(changes.isEmpty)
        permissions.writable = true
        await model.refresh()
        await model.setMemoryIsolation(botID: "main", excluded: true)
        #expect(changes == [true])
    }

    @Test func uploadProducesDraftWithoutChangingProfileUntilSave() async {
        var uploads = 0
        let model = SettingsBotProfileModel(
            load: { .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, supportsAvatarUpload: true, bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false)
            ]) }, rename: { _, _, _ in }, uploadAvatar: { _, data, mime in
                uploads += 1
                #expect(data == Data([1, 2]))
                #expect(mime == "image/png")
                return "/avatar/image.png"
            }
        )
        await model.refresh()
        let path = await model.uploadAvatar(data: Data([1, 2]), mimeType: "image/png")
        #expect(path == "/avatar/image.png")
        #expect(uploads == 1)
    }

    @Test func profileSaveSendsNameAndSelectedImageTogether() async {
        var result: [String] = []
        let model = SettingsBotProfileModel(
            load: { .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false)
            ]) }, rename: { _, _, _ in result.append("unexpected rename") },
            updateProfile: { _, id, name, image in result = [id, name, image] }
        )
        await model.refresh()
        await model.saveName(botID: "main", name: "Helper", avatarImageURL: "/avatar/image.png")
        #expect(result == ["main", "Helper", "/avatar/image.png"])
    }

    @Test func failedAvatarUploadReportsError() async {
        let model = SettingsBotProfileModel(
            load: { .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, supportsAvatarUpload: true, bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false)
            ]) }, rename: { _, _, _ in }, uploadAvatar: { _, _, _ in
                throw GoatCoreError.coreBindingNotAttached(operation: "upload")
            }
        )
        await model.refresh()
        let path = await model.uploadAvatar(data: Data([1]), mimeType: "image/png")
        #expect(path == nil)
        #expect(model.error != nil)
        #expect(!model.busy)
    }

    @Test func avatarGenerationIsPreviewedBeforeAdoption() async {
        var adopted: [String] = []
        let model = SettingsBotProfileModel(
            load: { .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, imageModels: ["provider::model"], bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false)
            ]) }, rename: { _, _, _ in },
            generateAvatar: { _, prompt, _ in
                #expect(prompt == "A goat")
                return .init(mediaID: "image-1", previewURL: "/preview/image-1")
            }, adoptAvatar: { _, mediaID in adopted.append(mediaID); return "/avatars/image-1" }
        )
        await model.refresh()
        let candidate = await model.generateAvatar(prompt: "A goat", model: "provider::model")
        #expect(candidate?.mediaID == "image-1")
        #expect(adopted.isEmpty)
        let path = await model.adoptAvatar(mediaID: "image-1")
        #expect(adopted == ["image-1"])
        #expect(path == "/avatars/image-1")
    }

    @Test func profileColorAndAvatarAreSavedTogether() async {
        var received: SettingsBotProfileUpdate?
        let model = SettingsBotProfileModel(
            load: { .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, supportsColor: true, bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false)
            ]) }, rename: { _, _, _ in },
            saveProfile: { _, _, update in received = update }
        )
        await model.refresh()
        await model.saveProfile(botID: "main", update: .init(name: "Helper", avatarImageURL: "/avatar/image.png", colorChanged: true, color: "#5F6672"))
        #expect(received?.name == "Helper")
        #expect(received?.avatarImageURL == "/avatar/image.png")
        #expect(received?.color == "#5F6672")
    }

    @Test func failedReloadDoesNotLeaveReadableProfileVisible() async {
        final class Reader { var fail = false }
        let reader = Reader()
        let model = SettingsBotProfileModel(
            load: {
                if reader.fail { throw GoatCoreError.coreBindingNotAttached(operation: "profile read") }
                return .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, bots: [
                    .init(id: "main", name: "GOAT Bot", isMain: true, archived: false)
                ])
            }, rename: { _, _, _ in }
        )
        await model.refresh()
        #expect(model.snapshot?.bots.count == 1)
        reader.fail = true
        await model.refresh()
        #expect(model.snapshot == nil)
        #expect(model.error != nil)
    }

    @Test func offlineReloadKeepsProfileButBlocksChanges() async {
        final class Reader { var offline = false }
        let reader = Reader()
        var writes = 0
        let model = SettingsBotProfileModel(
            load: {
                if reader.offline { throw GoatCoreError.environmentOffline(environmentID: "home") }
                return .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, bots: [
                    .init(id: "main", name: "GOAT Bot", isMain: true, archived: false)
                ])
            }, rename: { _, _, _ in writes += 1 }
        )
        await model.refresh()
        reader.offline = true
        await model.refresh()
        #expect(model.snapshot?.bots.first?.name == "GOAT Bot")
        #expect(model.snapshot?.connected == false)
        await model.saveName(botID: "main", name: "Helper")
        #expect(writes == 0)
    }

    @Test func unsupportedProfileIsHidden() async {
        let model = SettingsBotProfileModel(load: {
            .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: false, bots: [])
        }, rename: { _, _, _ in })
        await model.refresh()
        #expect(!model.profileVisible)
    }

    @Test func profileSheetSavesRuntimeAndPurposeWithOtherEdits() async {
        var received: SettingsBotProfileUpdate?
        let model = SettingsBotProfileModel(load: {
            .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false)
            ])
        }, rename: { _, _, _ in }, saveProfile: { _, _, update in received = update })
        await model.refresh()
        await model.saveProfile(botID: "main", update: .init(name: "Helper", avatarImageURL: nil,
            colorChanged: false, color: nil, purpose: "Research", runtimeMode: "approval-required", finalConfirm: true))
        #expect(received?.purpose == "Research")
        #expect(received?.runtimeMode == "approval-required")
        #expect(received?.finalConfirm == true)
    }

    @Test func unsupportedInstructionsAreNotSent() async {
        var calls = 0
        let model = SettingsBotProfileModel(load: {
            .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false)
            ])
        }, rename: { _, _, _ in }, saveProfile: { _, _, _ in calls += 1 })
        await model.refresh()
        await model.saveProfile(botID: "main", update: .init(name: "Helper", avatarImageURL: nil,
            colorChanged: false, color: nil, instructions: "Follow the project guide"))
        #expect(calls == 0)
    }

    @Test func animatedFaceCanReplaceImageAndKeepCropChoice() async {
        var received: SettingsBotProfileUpdate?
        let model = SettingsBotProfileModel(load: {
            .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false, avatarImageURL: "/old")
            ])
        }, rename: { _, _, _ in }, saveProfile: { _, _, update in received = update })
        await model.refresh()
        await model.saveProfile(botID: "main", update: .init(name: "GOAT Bot", avatarImageURL: nil,
            colorChanged: false, color: nil, avatarImageChanged: true, avatar: "goat", avatarCrop: "circle"))
        #expect(received?.avatarImageChanged == true)
        #expect(received?.avatarImageURL == nil)
        #expect(received?.avatar == "goat")
        #expect(received?.avatarCrop == "circle")
    }

    @Test func avatarPreviewLoadsThroughTheHomeClient() async throws {
        var requested: [String] = []
        let model = SettingsBotProfileModel(load: {
            .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true, bots: [
                .init(id: "main", name: "GOAT Bot", isMain: true, archived: false)
            ])
        }, rename: { _, _, _ in }, loadAvatar: { environment, path in
            requested = [environment, path]
            return Data([1, 2])
        })
        await model.refresh()
        let data = try await model.loadAvatar(path: "/avatar/image")
        #expect(requested == ["home", "/avatar/image"])
        #expect(data == Data([1, 2]))
    }

    @Test func profileEditCapabilityMustBeExplicit() {
        let snapshot = SettingsBotProfileSnapshot(environmentID: "home", connected: true, writable: true, bots: [])
        #expect(!snapshot.supportsProfileEditing)
    }

    @Test func avatarPreviewIsNotReadAfterAccessIsLost() async {
        final class Reader { var denied = false }
        let reader = Reader()
        var calls = 0
        let model = SettingsBotProfileModel(load: {
            if reader.denied { throw GoatCoreError.coreBindingNotAttached(operation: "read") }
            return .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true,
                bots: [.init(id: "main", name: "GOAT Bot", isMain: true, archived: false)])
        }, rename: { _, _, _ in }, loadAvatar: { _, _ in calls += 1; return Data([1]) })
        await model.refresh()
        reader.denied = true
        await model.refresh()
        do { _ = try await model.loadAvatar(path: "/avatar"); Issue.record("Preview was unexpectedly read") }
        catch { }
        #expect(calls == 0)
    }

    @Test func editingPurposeDoesNotResendUnchangedName() async {
        var received: SettingsBotProfileUpdate?
        let model = SettingsBotProfileModel(load: {
            .init(environmentID: "home", connected: true, writable: true, supportsProfileEditing: true,
                bots: [.init(id: "main", name: "GOAT Bot", isMain: true, archived: false)])
        }, rename: { _, _, _ in }, saveProfile: { _, _, update in received = update })
        await model.refresh()
        await model.saveProfile(botID: "main", update: .init(name: nil, avatarImageURL: nil,
            colorChanged: false, color: nil, purpose: "Research"))
        #expect(received != nil)
        #expect(received?.name == nil)
        #expect(received?.purpose == "Research")
    }

    @Test func toolSummariesDistinguishAllNoneAndNamed() {
        #expect(SettingsBotToolSelection.all.summary == "All")
        #expect(SettingsBotToolSelection.names([]).summary == "None")
        #expect(SettingsBotToolSelection.names(["alpha", "beta"]).summary == "alpha, beta")
    }
}
