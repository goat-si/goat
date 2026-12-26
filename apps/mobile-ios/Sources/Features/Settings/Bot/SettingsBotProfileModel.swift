import Foundation
import Observation

// RN: SettingsGoatBotRouteScreen.tsx:285-322, 369-408.
@Observable @MainActor
final class SettingsBotProfileModel {
    private let load: @MainActor () async throws -> SettingsBotProfileSnapshot
    private let rename: @MainActor (String, String, String) async throws -> Void
    private let archive: @MainActor (String, String, Bool) async throws -> Void
    private let reset: @MainActor (String, String) async throws -> Void
    private let clearSession: @MainActor (String, String) async throws -> Void
    private let changeIsolation: @MainActor (String, String, Bool) async throws -> Void
    private let upload: @MainActor (String, Data, String) async throws -> String
    private let updateProfile: @MainActor (String, String, String, String) async throws -> Void
    private let generate: @MainActor (String, String, String?) async throws -> SettingsBotAvatarCandidate
    private let adopt: @MainActor (String, String) async throws -> String
    private let saveProfileUpdate: @MainActor (String, String, SettingsBotProfileUpdate) async throws -> Void
    private let readAvatar: @MainActor (String, String) async throws -> Data
    private var savedIsolation: [String: (value: Bool, readSerial: UInt)] = [:]
    private var readSerial: UInt = 0
    private(set) var snapshot: SettingsBotProfileSnapshot?
    private(set) var error: String?
    private(set) var busy = false
    private(set) var feedback: String?
    let aiDataScope = "bot-picture:\(UUID().uuidString)"
    var profileVisible: Bool { snapshot?.supportsProfileEditing == true }
    init(load: @escaping @MainActor () async throws -> SettingsBotProfileSnapshot,
         rename: @escaping @MainActor (String, String, String) async throws -> Void,
         setArchived: @escaping @MainActor (String, String, Bool) async throws -> Void = { _, _, _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "setBotProfileArchived")
         }, resetMemory: @escaping @MainActor (String, String) async throws -> Void = { _, _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "resetSettingsBotMemory")
         }, resetSession: @escaping @MainActor (String, String) async throws -> Void = { _, _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "resetSettingsBotSession")
         }, setMemoryIsolation: @escaping @MainActor (String, String, Bool) async throws -> Void = { _, _, _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "setSettingsBotMemoryIsolation")
         }, uploadAvatar: @escaping @MainActor (String, Data, String) async throws -> String = { _, _, _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "uploadSettingsBotAvatar")
         }, updateProfile: @escaping @MainActor (String, String, String, String) async throws -> Void = { _, _, _, _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "updateSettingsBotProfile")
         }, generateAvatar: @escaping @MainActor (String, String, String?) async throws -> SettingsBotAvatarCandidate = { _, _, _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "generateSettingsBotAvatar")
         }, adoptAvatar: @escaping @MainActor (String, String) async throws -> String = { _, _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "adoptSettingsBotAvatar")
         }, saveProfile: @escaping @MainActor (String, String, SettingsBotProfileUpdate) async throws -> Void = { _, _, _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "saveSettingsBotProfile")
         }, loadAvatar: @escaping @MainActor (String, String) async throws -> Data = { _, _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "loadSettingsBotAvatar")
         }) {
        self.load = load; self.rename = rename; self.archive = setArchived
        self.reset = resetMemory; self.clearSession = resetSession; self.changeIsolation = setMemoryIsolation
        self.upload = uploadAvatar; self.updateProfile = updateProfile
        self.generate = generateAvatar; self.adopt = adoptAvatar
        self.saveProfileUpdate = saveProfile
        self.readAvatar = loadAvatar
    }
    func refresh() async {
        readSerial += 1
        let started = readSerial
        do {
            snapshot = try await load()
            savedIsolation = savedIsolation.filter { $0.value.readSerial >= started }
            error = nil
        }
        catch {
            if let coreError = error as? GoatCoreError, case .environmentOffline = coreError, let previous = snapshot {
                snapshot = .init(environmentID: previous.environmentID, connected: false, writable: previous.writable,
                                 supportsProfileEditing: previous.supportsProfileEditing,
                                 canManage: previous.canManage, supportsMemoryIsolation: previous.supportsMemoryIsolation,
                                 supportsAvatarUpload: previous.supportsAvatarUpload, supportsColor: previous.supportsColor,
                                 supportsInstructions: previous.supportsInstructions, supportsTools: previous.supportsTools,
                                 imageModels: previous.imageModels, bots: previous.bots)
            } else { snapshot = nil; savedIsolation = [:] }
            self.error = SettingsBotErrorFormatter.message(error, fallback: "Couldn't load bot profile. Try again.")
        }
    }
    func saveName(botID: String, name: String, avatarImageURL: String? = nil) async {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let snapshot, snapshot.supportsProfileEditing, snapshot.connected, snapshot.writable, !busy, !name.isEmpty,
              snapshot.bots.contains(where: { $0.id == botID && !$0.archived }) else { return }
        busy = true; error = nil
        do {
            if let avatarImageURL { try await updateProfile(snapshot.environmentID, botID, name, avatarImageURL) }
            else { try await rename(snapshot.environmentID, botID, name) }
            await refresh()
        }
        catch { self.error = SettingsBotErrorFormatter.message(error, fallback: "Couldn't save bot profile. Try again.") }
        busy = false
    }
    func setArchived(botID: String, archived: Bool, confirmed: Bool) async {
        guard let snapshot, snapshot.supportsProfileEditing, snapshot.connected, snapshot.canManage, !busy,
              (!archived || confirmed), snapshot.bots.contains(where: {
                  $0.id == botID && !$0.isMain && $0.archived != archived
              }) else { return }
        busy = true; error = nil
        do { try await archive(snapshot.environmentID, botID, archived); await refresh() }
        catch { self.error = SettingsBotErrorFormatter.message(error, fallback: "Couldn't change bot archive status. Try again.") }
        busy = false
    }
    func resetMemory(botID: String, confirmed: Bool) async {
        guard let snapshot, snapshot.supportsProfileEditing, snapshot.connected, !busy, confirmed,
              snapshot.bots.contains(where: { $0.id == botID && !$0.archived }) else { return }
        busy = true; feedback = nil; error = nil
        do {
            try await reset(snapshot.environmentID, botID)
            feedback = "Bot memory reset. Active sessions will start fresh without prior memory."
        } catch { self.error = SettingsBotErrorFormatter.message(error, fallback: "Couldn't reset bot memory. Try again.") }
        busy = false
    }
    func resetSession(botID: String) async {
        guard let snapshot, snapshot.supportsProfileEditing, snapshot.connected, !busy,
              let bot = snapshot.bots.first(where: { $0.id == botID && !$0.archived }),
              let threadID = bot.sessionThreadID else { return }
        busy = true; feedback = nil; error = nil
        do {
            try await clearSession(snapshot.environmentID, threadID)
            feedback = "Session reset. The next message starts a fresh context."
        } catch { self.error = SettingsBotErrorFormatter.message(error, fallback: "Couldn't reset the session. Try again.") }
        busy = false
    }
    func memoryIsSeparate(_ bot: SettingsBotProfile) -> Bool { savedIsolation[bot.id]?.value ?? bot.excludeSharedMemory }
    func setMemoryIsolation(botID: String, excluded: Bool) async {
        guard let snapshot, snapshot.supportsProfileEditing, snapshot.connected, snapshot.writable, snapshot.supportsMemoryIsolation, !busy,
              snapshot.bots.contains(where: { $0.id == botID && !$0.archived }) else { return }
        busy = true; error = nil
        do { try await changeIsolation(snapshot.environmentID, botID, excluded); savedIsolation[botID] = (excluded, readSerial) }
        catch { self.error = SettingsBotErrorFormatter.message(error, fallback: "Couldn't change bot memory. Try again.") }
        busy = false
    }
    func uploadAvatar(data: Data, mimeType: String) async -> String? {
        guard let snapshot, snapshot.supportsProfileEditing, snapshot.connected, snapshot.writable, snapshot.supportsAvatarUpload, !busy, !data.isEmpty else { return nil }
        busy = true; error = nil
        defer { busy = false }
        do { return try await upload(snapshot.environmentID, data, mimeType) }
        catch { self.error = SettingsBotErrorFormatter.message(error, fallback: "Couldn't upload image. Try again."); return nil }
    }
    func photoReadFailed() { error = "Could not read the selected photo." }
    func beginEditing() { error = nil }
    /// Save from the Edit profile sheet. Returns true when the sheet may close: nothing changed (an earlier photo or
    /// avatar error is cleared, nothing is sent) or the save went through (MobileBotProfileSheet.tsx closes then too).
    func submitProfile(botID: String, update: SettingsBotProfileUpdate?) async -> Bool {
        guard let update else { error = nil; return true }
        await saveProfile(botID: botID, update: update)
        return error == nil
    }
    func loadAvatar(path: String) async throws -> Data {
        guard let snapshot, snapshot.supportsProfileEditing, snapshot.connected else {
            throw GoatCoreError.coreBindingNotAttached(operation: "loadSettingsBotAvatar")
        }
        return try await readAvatar(snapshot.environmentID, path)
    }
    func saveProfile(botID: String, update: SettingsBotProfileUpdate) async {
        let name = update.name?.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let snapshot, snapshot.supportsProfileEditing, snapshot.connected, snapshot.writable, !busy,
              name?.isEmpty != true,
              (!update.colorChanged || snapshot.supportsColor), (update.instructions == nil || snapshot.supportsInstructions),
              snapshot.bots.contains(where: { $0.id == botID && !$0.archived }) else { return }
        busy = true; error = nil
        let clean = SettingsBotProfileUpdate(name: name, avatarImageURL: update.avatarImageURL,
            colorChanged: update.colorChanged, color: update.color, purpose: update.purpose,
            runtimeMode: update.runtimeMode, finalConfirm: update.finalConfirm, instructions: update.instructions,
            avatarImageChanged: update.avatarImageChanged, avatar: update.avatar, avatarCrop: update.avatarCrop)
        do { try await saveProfileUpdate(snapshot.environmentID, botID, clean); await refresh() }
        catch { self.error = SettingsBotErrorFormatter.message(error, fallback: "Couldn't save bot profile. Try again.") }
        busy = false
    }
    func generateAvatar(prompt: String, model: String?) async -> SettingsBotAvatarCandidate? {
        guard let snapshot, snapshot.supportsProfileEditing, snapshot.connected, snapshot.writable, !busy, !snapshot.imageModels.isEmpty,
              model.map({ snapshot.imageModels.contains($0) }) ?? true,
              await AIDataConsentGate.shared.confirm(
                  AIDataRecipient(
                      imageModel: model, among: snapshot.imageModels, computerID: snapshot.environmentID,
                      computerName: GoatMachineNameDirectory.shared.name(for: snapshot.environmentID)
                  ), in: aiDataScope
              ), !busy else { return nil }
        busy = true; error = nil
        defer { busy = false }
        do { return try await generate(snapshot.environmentID, prompt, model) }
        catch { self.error = SettingsBotErrorFormatter.message(error, fallback: "Couldn't generate image. Try again."); return nil }
    }
    func adoptAvatar(mediaID: String) async -> String? {
        guard let snapshot, snapshot.supportsProfileEditing, snapshot.connected, snapshot.writable, !busy, !snapshot.imageModels.isEmpty else { return nil }
        busy = true; error = nil
        defer { busy = false }
        do { return try await adopt(snapshot.environmentID, mediaID) }
        catch { self.error = SettingsBotErrorFormatter.message(error, fallback: "Couldn't apply generated image. Try again."); return nil }
    }
}
