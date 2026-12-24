import SwiftUI

// MARK: - Session Status Sheet (`/status`, RN `ComposerStatusSheet.tsx`)

struct ThreadSessionStatusSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @Bindable var viewModel: ThreadDetailViewModel
    let chrome: ThreadChromeViewModel

    private var modelSummary: String {
        if case .loaded(let detail) = viewModel.loadState {
            let label = detail.activeModelLabel.trimmingCharacters(in: .whitespacesAndNewlines)
            if !label.isEmpty { return label }
        }
        let configured = viewModel.composerConfig.modelID.trimmingCharacters(in: .whitespacesAndNewlines)
        return configured.isEmpty ? "Default model" : configured
    }

    private var machineSummary: String {
        let baseName: String = {
            if case .loaded(let detail) = viewModel.loadState, !detail.summary.machineName.isEmpty {
                return detail.summary.machineName
            }
            return viewModel.machineID ?? "Connected host"
        }()
        if viewModel.isMachineOffline || viewModel.connection.phase == .offline || viewModel.connection.phase == .refused {
            return "\(baseName) (offline)"
        }
        if viewModel.connection.phase == .connecting || viewModel.connection.phase == .reconnecting {
            return "\(baseName) (reconnecting…)"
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
        return "No workspace"
    }

    private var runSummary: String {
        if viewModel.isStreamingActive || viewModel.runState.phase == .running {
            return "Working"
        }
        if viewModel.runState.canResume {
            return "Paused (resumable)"
        }
        let count = viewModel.messages.count
        return count == 1 ? "Idle · 1 message" : "Idle · \(count) messages"
    }

    var body: some View {
        NavigationStack {
            List {
                statusRow(title: "Model", value: modelSummary)
                statusRow(title: "Machine", value: machineSummary)
                statusRow(title: "Workspace", value: workspaceSummary)
                contextRow
                statusRow(title: "Session", value: runSummary)
            }
            .navigationTitle("Session status")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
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
            return GoatL10n.isKoreanLocale(locale) ? "아직 보고된 사용량이 없습니다" : "No usage reported yet"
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
