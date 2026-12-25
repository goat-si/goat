import Foundation
import Observation

// RN: MobileBackupModelsSection.tsx:52-121, 144-195.
@Observable @MainActor
final class SettingsBotModelsModel {
    private let load: @MainActor () async throws -> SettingsBotModelsSnapshot
    private let saveFallbacks: @MainActor (String, String, [SettingsBotFallback]) async throws -> Void
    private let selectModel: @MainActor (String, String, SettingsBotModelChoice) async throws -> Void
    private let saveRouting: @MainActor (String, SettingsBotRoutingUpdate) async throws -> Void
    private(set) var snapshot: SettingsBotModelsSnapshot?
    private(set) var error: String?
    private(set) var busy = false
    init(load: @escaping @MainActor () async throws -> SettingsBotModelsSnapshot,
         saveFallbacks: @escaping @MainActor (String, String, [SettingsBotFallback]) async throws -> Void,
         selectModel: @escaping @MainActor (String, String, SettingsBotModelChoice) async throws -> Void = { _, _, _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "setSettingsBotModel")
         }, saveRouting: @escaping @MainActor (String, SettingsBotRoutingUpdate) async throws -> Void = { _, _ in
             throw GoatCoreError.coreBindingNotAttached(operation: "setSettingsBotRouting")
         }) {
        self.load = load; self.saveFallbacks = saveFallbacks; self.selectModel = selectModel; self.saveRouting = saveRouting
    }
    func refresh() async {
        do { snapshot = try await load(); error = nil }
        catch {
            if let coreError = error as? GoatCoreError, case .environmentOffline = coreError, let previous = snapshot {
                snapshot = .init(environmentID: previous.environmentID, botID: previous.botID, connected: false,
                    writable: previous.writable, selected: previous.selected, choices: previous.choices,
                    backupsSupported: previous.backupsSupported, fallbacks: previous.fallbacks,
                    sessionRouting: previous.sessionRouting, autoPlacement: previous.autoPlacement,
                    settingsWritable: previous.settingsWritable)
            } else { snapshot = nil }
            self.error = SettingsBotErrorFormatter.message(error, fallback: GoatL10n.sourceText("Couldn't load bot model settings. Try again."))
        }
    }
    func select(_ choice: SettingsBotModelChoice) async {
        guard let snapshot, snapshot.connected, snapshot.writable, !busy,
              snapshot.choices.contains(choice), !choice.sameSelection(as: snapshot.selected) else { return }
        busy = true; error = nil
        do { try await selectModel(snapshot.environmentID, snapshot.botID, choice); await refresh() }
        catch { self.error = SettingsBotErrorFormatter.message(error, fallback: GoatL10n.sourceText("Couldn't save bot model. Try again.")) }
        busy = false
    }
    func setSessionRouting(_ enabled: Bool) async {
        guard snapshot?.sessionRouting != nil else { return }
        await changeRouting(.sessionRouting(enabled ? "session" : "reception"))
    }
    func setAutoPlacement(_ enabled: Bool) async {
        guard snapshot?.autoPlacement != nil else { return }
        await changeRouting(.autoPlacement(enabled))
    }
    private func changeRouting(_ update: SettingsBotRoutingUpdate) async {
        guard let snapshot, snapshot.connected, snapshot.settingsWritable, !busy else { return }
        busy = true; error = nil
        do { try await saveRouting(snapshot.environmentID, update); await refresh() }
        catch { self.error = SettingsBotErrorFormatter.message(error, fallback: GoatL10n.sourceText("Couldn't save bot settings. Try again.")) }
        busy = false
    }
    func addBackup(_ choice: SettingsBotModelChoice, consented: Bool, consentFrom: SettingsBotModelChoice? = nil) async {
        guard let snapshot, snapshot.connected, snapshot.writable, snapshot.backupsSupported, !busy,
              snapshot.choices.contains(choice), !choice.sameSelection(as: snapshot.selected),
              snapshot.fallbacks.count < 4, !snapshot.fallbacks.contains(where: { $0.selection.sameSelection(as: choice) }) else { return }
        let crossProvider = choice.instanceID != snapshot.selected.instanceID
        if crossProvider {
            guard consented, let consentFrom, consentFrom.sameSelection(as: snapshot.selected) else {
                if consented { error = GoatL10n.sourceText("GOAT Bot's model changed. Review the backup again.") }
                return
            }
        }
        let consent = crossProvider ? SettingsBotFallbackConsent(fromProvider: snapshot.selected.instanceID,
            selection: choice, consentedAt: Date(), scope: "bot_fallback") : nil
        await save(snapshot, fallbacks: snapshot.fallbacks + [.init(selection: choice, consent: consent)])
    }
    func removeBackup(_ choice: SettingsBotModelChoice) async {
        guard let snapshot, snapshot.connected, snapshot.writable, snapshot.backupsSupported, !busy else { return }
        await save(snapshot, fallbacks: snapshot.fallbacks.filter { !$0.selection.sameSelection(as: choice) })
    }
    private func save(_ snapshot: SettingsBotModelsSnapshot, fallbacks: [SettingsBotFallback]) async {
        guard fallbacks.count <= 4 else { error = GoatL10n.sourceText("Up to 4 backup models."); return }
        for (index, item) in fallbacks.enumerated() {
            guard !item.selection.sameSelection(as: snapshot.selected),
                  !fallbacks.prefix(index).contains(where: { $0.selection.sameSelection(as: item.selection) }) else {
                error = GoatL10n.sourceText("This backup can't be added."); return
            }
            if item.selection.instanceID != snapshot.selected.instanceID {
                guard let consent = item.consent, consent.scope == "bot_fallback",
                      consent.fromProvider == snapshot.selected.instanceID, consent.selection.sameSelection(as: item.selection) else {
                    error = GoatL10n.sourceText("This backup can't be added."); return
                }
            }
        }
        busy = true; error = nil
        do { try await saveFallbacks(snapshot.environmentID, snapshot.botID, fallbacks); await refresh() }
        catch { self.error = SettingsBotErrorFormatter.message(error, fallback: GoatL10n.sourceText("Couldn't save backup models. Try again.")) }
        busy = false
    }
}
