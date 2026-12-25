import Foundation
import Observation

// RN: MobileProactiveBotSection.tsx:113-216.
@Observable @MainActor
final class SettingsBotProactiveModel {
    typealias SavePatch = @MainActor (String, @escaping @MainActor (inout SettingsBotProactiveSettings) -> Void) async throws -> Void
    typealias Live = @MainActor (String) async -> SettingsBotProactiveSettings?
    private let load: @MainActor () async throws -> SettingsBotProactiveSnapshot
    private let save: @MainActor (String, SettingsBotProactiveSettings) async throws -> Void
    private let savePatch: SavePatch?
    private let live: Live?
    private let run: @MainActor (String) async throws -> String
    private let token: @MainActor (String, String?) async throws -> Void
    private let unmute: @MainActor (String, String, String) async throws -> Void
    private let workMachine: @MainActor (String, String?) async throws -> Void
    private(set) var snapshot: SettingsBotProactiveSnapshot?
    private(set) var error: String?
    private(set) var feedback: String?
    private(set) var busy = false
    init(load: @escaping @MainActor () async throws -> SettingsBotProactiveSnapshot,
         save: @escaping @MainActor (String, SettingsBotProactiveSettings) async throws -> Void,
         savePatch: SavePatch? = nil,
         live: Live? = nil,
         run: @escaping @MainActor (String) async throws -> String = { _ in throw GoatCoreError.coreBindingNotAttached(operation: "runProactiveBot") },
         token: @escaping @MainActor (String, String?) async throws -> Void = { _, _ in throw GoatCoreError.coreBindingNotAttached(operation: "setProactiveDiscordToken") },
         unmute: @escaping @MainActor (String, String, String) async throws -> Void = { _, _, _ in throw GoatCoreError.coreBindingNotAttached(operation: "unmuteProactiveSource") },
         workMachine: @escaping @MainActor (String, String?) async throws -> Void = { _, _ in throw GoatCoreError.coreBindingNotAttached(operation: "setProactiveWorkMachine") }) {
        self.load = load; self.save = save; self.savePatch = savePatch; self.live = live; self.run = run; self.token = token; self.unmute = unmute; self.workMachine = workMachine
    }
    func refresh() async {
        do { snapshot = try await load(); error = nil }
        catch {
            if let coreError = error as? GoatCoreError, case .environmentOffline = coreError, let previous = snapshot {
                snapshot = .init(environmentID: previous.environmentID, computer: previous.computer, connected: false,
                    canWrite: previous.canWrite, canOperate: previous.canOperate,
                    discordTokenConfigured: previous.discordTokenConfigured, settings: previous.settings, audit: previous.audit,
                    settingsLoaded: previous.settingsLoaded)
            } else { snapshot = nil }
            self.error = SettingsBotErrorFormatter.message(error, fallback: GoatL10n.sourceText("Couldn't load Proactive Bot settings. Try again."))
        }
    }
    /// Shows what the computer pushed since the page was read, such as a change made in chat or on the desktop.
    func followLiveSettings() async {
        guard !busy, let live, let shown = snapshot, shown.settingsLoaded, let current = await live(shown.environmentID),
              !busy, snapshot == shown, current != shown.settings else { return }
        snapshot = shown.replacing(settings: current)
    }
    /// Applies one change to the settings the computer has now, never to the copy on this page.
    func update(_ change: @escaping @MainActor (inout SettingsBotProactiveSettings) -> Void) async {
        guard let snapshot, snapshot.settingsLoaded, snapshot.connected, snapshot.canWrite, !busy else { return }
        busy = true; error = nil; feedback = nil
        do {
            if let savePatch {
                try await savePatch(snapshot.environmentID, change)
            } else {
                let latest = try await load()
                guard latest.environmentID == snapshot.environmentID, latest.settingsLoaded, latest.connected, latest.canWrite else {
                    throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Couldn't load Proactive Bot settings. Try again."))
                }
                var next = latest.settings
                change(&next)
                try await save(latest.environmentID, next)
            }
            await refresh()
        }
        catch { self.error = SettingsBotErrorFormatter.message(error, fallback: GoatL10n.sourceText("Couldn't save Proactive Bot settings. Try again.")) }
        busy = false
    }
    func saveTime(_ text: String) async {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.range(of: "^([01][0-9]|2[0-3]):[0-5][0-9]$", options: .regularExpression) != nil else {
            error = GoatL10n.sourceText("Enter time as HH:MM in 24-hour format (for example 08:30)."); return
        }
        await update { $0.morningBriefingTime = trimmed }
    }
    func runNow() async {
        guard let snapshot, snapshot.connected, snapshot.canOperate, snapshot.settings.enabled, !busy else { return }
        busy = true; error = nil
        do { feedback = try await run(snapshot.environmentID); await refresh() }
        catch { self.error = SettingsBotErrorFormatter.message(error, fallback: GoatL10n.sourceText("Couldn't run the briefing. Try again.")) }
        busy = false
    }
    func setToken(_ value: String?) async -> Bool {
        guard let snapshot, snapshot.connected, snapshot.canWrite, !busy else { return false }
        busy = true; error = nil
        defer { busy = false }
        do { try await token(snapshot.environmentID, value); await refresh(); return true }
        catch { self.error = SettingsBotErrorFormatter.message(error, fallback: GoatL10n.sourceText("Couldn't update the Discord token. Try again.")); return false }
    }
    func unmuteSource(kind: String, sourceID: String) async {
        guard let snapshot, snapshot.connected, snapshot.canOperate, !busy else { return }
        busy = true; error = nil
        do { try await unmute(snapshot.environmentID, kind, sourceID); await refresh() }
        catch { self.error = SettingsBotErrorFormatter.message(error, fallback: GoatL10n.sourceText("Couldn't unmute this source. Try again.")) }
        busy = false
    }

    func setWorkMachine(_ machineID: String?) async {
        guard let snapshot, snapshot.settingsLoaded, snapshot.connected, snapshot.canOperate, !busy else { return }
        busy = true; error = nil
        do { try await workMachine(snapshot.environmentID, machineID); await refresh() }
        catch { self.error = SettingsBotErrorFormatter.message(error, fallback: GoatL10n.sourceText("Couldn't change the bot work machine. Try again.")) }
        busy = false
    }
}
