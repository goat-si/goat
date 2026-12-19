import Foundation

/// History and Configure tab actions for SettingsMemoryV2ViewModel
/// (apps/mobile/src/features/settings/MemoryV2Screen.tsx:900-941, 1280-1560).
public extension SettingsMemoryV2ViewModel {
    // MARK: - History Actions

    func isRunExpanded(_ runID: String) -> Bool { expandedRunIDs.contains(runID) }

    func toggleExpandedRun(_ runID: String) {
        if expandedRunIDs.contains(runID) { expandedRunIDs.remove(runID) } else { expandedRunIDs.insert(runID) }
    }

    func isRunReverted(_ run: SettingsMemoryV2HistoryRun) -> Bool {
        run.revertedBy != nil || revertedRunIDs.contains(run.runID)
    }

    func confirmRevert(_ run: SettingsMemoryV2HistoryRun) async {
        guard let handler = actions.onRevertRun else {
            notice = "Revert is not available for this connection."
            return
        }
        do {
            let feedback = try await handler(run.runID)
            revertedRunIDs.insert(run.runID)
            confirmRevertRunID = nil
            var parts = ["Reverted \(feedback.restoredCount) file(s)."]
            if feedback.skippedTombstoned > 0 {
                parts.append("\(feedback.skippedTombstoned) permanently forgotten item(s) stayed removed.")
            }
            if !feedback.mergedPaths.isEmpty {
                parts.append("Preserved later edits in: \(feedback.mergedPaths.joined(separator: ", "))")
            }
            notice = parts.joined(separator: " ")
        } catch {
            let msg = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            notice = msg.isEmpty ? "Could not revert this run." : msg
        }
    }

    // MARK: - Configure Actions

    func toggleMemory(_ enabled: Bool) async {
        guard let handler = actions.onToggleMemory else { return }
        await runSettingsAction({ try await handler(enabled) }) { self.overrideMemoryEnabled = enabled }
    }

    func changeRetention(_ next: String) async {
        guard !settingsBusy, next != retention, let handler = actions.onChangeRetention else { return }
        await runSettingsAction({ try await handler(next) }) { self.overrideRetention = next }
    }

    func toggleL1Approval(_ requireApproval: Bool) async {
        guard let handler = actions.onToggleL1Approval else { return }
        await runSettingsAction({ try await handler(requireApproval) }) { self.overrideRequireL1Approval = requireApproval }
    }

    func toggleDreamEnabled(_ enabled: Bool) async {
        guard let handler = actions.onToggleDreamEnabled else { return }
        await runSettingsAction({ try await handler(enabled) }) { self.overrideDreamEnabled = enabled }
    }

    func setDreamConsent(instanceID: String, allowed: Bool) async {
        guard let handler = dreamConsent?.onSetConsent else { return }
        await runSettingsAction({ try await handler(instanceID, allowed) }) {}
    }

    func startDreamNow() async {
        await runAction(actions.onDreamNow) {
            self.overrideDreamStage = .some(.collect)
            self.notice = "Consolidation started on Home leader."
        }
    }

    func cancelDream() async {
        await runAction(actions.onCancelDream) {
            self.overrideDreamStage = .some(nil)
            self.notice = "Consolidation cancelled."
        }
    }

    func toggleSemantic(_ enabled: Bool) async {
        guard let handler = actions.onToggleSemantic else {
            notice = "This action is not available for this connection."
            return
        }
        await runAction({ try await handler(enabled) }) {
            self.overrideSemanticEnabled = enabled
        }
    }

    func runSemanticAction(_ action: String) async {
        guard let handler = actions.onSemanticAction else {
            notice = "This action is not available for this connection."
            return
        }
        await runAction({ try await handler(action) }) {
            self.notice = action == "download" ? "Model download started." : "Search index rebuild started."
        }
    }

    func toggleSync(_ enabled: Bool) async {
        guard let handler = actions.onToggleSync else {
            notice = "This action is not available for this connection."
            return
        }
        await runAction({ try await handler(enabled) }) {
            self.overrideSyncEnabled = enabled
        }
    }

    func syncNow() async {
        await runAction(actions.onSyncNow) { self.notice = "Sync started." }
    }

    func toggleBotExcludeShared(botID: String, excluded: Bool) async {
        guard let handler = actions.onToggleBotExcludeShared else {
            notice = "This action is not available for this connection."
            return
        }
        await runAction({ try await handler(botID, excluded) }) {
            self.overrideBotIsolation[botID] = excluded
        }
    }

    func previewBotEffectivePrompt(botID: String) {
        scope = .bot(botID)
        onSelectTab?(.overview)
    }

    func compactStorage() async {
        guard let handler = actions.onCompact else {
            notice = "Compact is not available for this connection."
            return
        }
        do {
            let freed = try await handler()
            notice = SettingsMemoryV2Helpers.compactNotice(freedBytes: freed)
        } catch {
            let msg = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            notice = msg.isEmpty ? "Could not compact memory." : msg
        }
    }
}
