import Foundation
import Observation

/// Tools and cache of the bots on one computer.
@Observable @MainActor
final class SettingsBotToolsModel {
    private let environmentID: String
    private let service: any SettingsBotToolsServing
    private(set) var snapshot: SettingsBotToolsSnapshot?
    /// Why the page could not be read.
    private(set) var error: String?
    /// Why the last change was not saved. It stays while the page follows the computer, until the next change.
    private(set) var saveError: String?
    private(set) var isBusy = false

    init(environmentID: String, service: any SettingsBotToolsServing) {
        self.environmentID = environmentID
        self.service = service
    }

    var canEdit: Bool { snapshot?.isWritable == true && !isBusy }

    func refresh() async {
        do {
            snapshot = try await service.loadSettingsBotTools(environmentID: environmentID)
            error = nil
        } catch is CancellationError {
        } catch {
            self.error = SettingsBotErrorFormatter.message(error, fallback: BotL10n.toolsLoadFailed(GoatL10n.activeLocale))
        }
    }

    /// Why the list cannot be saved, in words.
    static func problem(_ selection: SettingsBotToolSelection, locale: Locale) -> String? {
        if selection.names.count > SettingsBotToolSelection.maxNames { return BotL10n.toolsTooMany(SettingsBotToolSelection.maxNames, locale) }
        // The host counts characters as Unicode scalars.
        if selection.names.contains(where: { $0.unicodeScalars.count > SettingsBotToolSelection.maxNameLength }) {
            return BotL10n.toolsTooLong(SettingsBotToolSelection.maxNameLength, locale)
        }
        return nil
    }

    /// An editor starts without the words of an earlier one.
    func startEditing() { saveError = nil }

    func save(
        _ selection: SettingsBotToolSelection, kind: SettingsBotToolKind, botID: String, editedFrom original: SettingsBotToolSelection
    ) async -> Bool {
        guard Self.problem(selection, locale: GoatL10n.activeLocale) == nil else { return false }
        return await change { try await $0.saveSettingsBotTools(environmentID: $1, botID: botID, kind: kind, selection: selection, editedFrom: original) }
    }

    func setCacheWindow(_ minutes: Int?, botID: String) async {
        _ = await change { try await $0.saveSettingsBotCacheWindow(environmentID: $1, botID: botID, minutes: minutes) }
    }

    private func change(_ body: (any SettingsBotToolsServing, String) async throws -> Void) async -> Bool {
        guard canEdit else { return false }
        isBusy = true
        saveError = nil
        defer { isBusy = false }
        do {
            try await body(service, environmentID)
            await refresh()
            return true
        } catch is SettingsBotToolsChanged {
            await refresh()
            saveError = BotL10n.toolsChanged(GoatL10n.activeLocale)
            return false
        } catch {
            saveError = SettingsBotErrorFormatter.message(error, fallback: BotL10n.toolsSaveFailed(GoatL10n.activeLocale))
            return false
        }
    }
}
