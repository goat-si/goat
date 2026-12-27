import SwiftUI

// MARK: - Session Status Sheet (`/status`, RN `ComposerStatusSheet.tsx`)

struct ThreadSessionStatusSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @Bindable var viewModel: ThreadDetailViewModel
    let chrome: ThreadChromeViewModel

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    private var modelSummary: String {
        if case .loaded(let detail) = viewModel.loadState {
            let label = detail.activeModelLabel.trimmingCharacters(in: .whitespacesAndNewlines)
            if !label.isEmpty { return label }
        }
        let configured = viewModel.composerConfig.modelID.trimmingCharacters(in: .whitespacesAndNewlines)
        return configured.isEmpty ? GoatL10n.sourceText("Default model", locale: effectiveLocale) : configured
    }

    private var machineSummary: String {
        let baseName: String = {
            if case .loaded(let detail) = viewModel.loadState, !detail.summary.machineName.isEmpty {
                return detail.summary.machineName
            }
            return viewModel.machineID ?? GoatL10n.sourceText("Connected host", locale: effectiveLocale)
        }()
        if viewModel.isMachineOffline || viewModel.connection.phase == .offline || viewModel.connection.phase == .refused {
            return GoatL10n.sourceText("\(baseName) (offline)", locale: effectiveLocale)
        }
        if viewModel.connection.phase == .connecting || viewModel.connection.phase == .reconnecting {
            return GoatL10n.sourceText("\(baseName) (reconnecting…)", locale: effectiveLocale)
        }
        return baseName
    }

    private var workspaceSummary: String {
        let branch = chrome.snapshot.gitStatus?.refName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let root: String = {
            if case .loaded(let detail) = viewModel.loadState {
                if let workspaceRoot = detail.workspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines), !workspaceRoot.isEmpty {
                    return workspaceRoot
                }
                if let label = detail.summary.projectLabel?.trimmingCharacters(in: .whitespacesAndNewlines), !label.isEmpty {
                    return label
                }
            }
            return ""
        }()
        if !branch.isEmpty && !root.isEmpty { return "\(branch) · \(root)" }
        if !branch.isEmpty { return branch }
        if !root.isEmpty { return root }
        return GoatL10n.sourceText("No workspace", locale: effectiveLocale)
    }

    private var runSummary: String {
        if viewModel.isStreamingActive || viewModel.runState.phase == .running {
            return GoatL10n.sourceText("Working", locale: effectiveLocale)
        }
        if viewModel.runState.canResume {
            return GoatL10n.sourceText("Paused (resumable)", locale: effectiveLocale)
        }
        let count = viewModel.messages.count
        return count == 1 ? GoatL10n.sourceText("Idle · 1 message", locale: effectiveLocale) : GoatL10n.sourceText("Idle · \(count) messages", locale: effectiveLocale)
    }

    var body: some View {
        NavigationStack {
            List {
                statusRow(title: GoatL10n.sourceText("Model", locale: effectiveLocale), value: modelSummary)
                statusRow(title: GoatL10n.sourceText("Machine", locale: effectiveLocale), value: machineSummary)
                statusRow(title: GoatL10n.sourceText("Workspace", locale: effectiveLocale), value: workspaceSummary)
                contextRow
                statusRow(title: GoatL10n.sourceText("Session", locale: effectiveLocale), value: runSummary)
            }
            .navigationTitle(GoatL10n.sourceText("Session status", locale: effectiveLocale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(GoatL10n.sourceText("Done", locale: effectiveLocale)) { dismiss() }
                }
            }
        }
        // The usage may have arrived while no screen listened.
        .task { await viewModel.refreshContextUsage() }
        .presentationDetents([.medium])
        .presentationDragIndicator(.visible)
    }

    private var contextRow: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        return statusRow(
            title: ThreadContextUsageL10n.title(locale: locale),
            value: Self.contextSummary(viewModel.contextUsageState.usage, locale: locale)
        )
    }

    /// RN `formatMobileContextUsageSummary` (`ComposerStatusSheet.tsx:34-56`): "42% used (84k / 200k tokens)".
    static func contextSummary(_ usage: ThreadContextUsage?, locale: Locale) -> String {
        guard let usage else {
            return GoatL10n.sourceText("No usage reported yet", locale: locale)
        }
        let used = ThreadContextUsageL10n.percent(usage, locale: locale)
        return usage.fraction == nil ? used : "\(used) (\(ThreadContextUsageL10n.tokens(usage, locale: locale)))"
    }

    private func statusRow(title: String, value: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
            Text(value)
                .font(.system(size: 15, weight: .regular))
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
        }
        .padding(.vertical, 2)
    }
}
