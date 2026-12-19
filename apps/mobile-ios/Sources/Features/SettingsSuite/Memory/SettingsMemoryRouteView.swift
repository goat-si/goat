import SwiftUI

/// apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:198-475 and MemoryV2Screen.tsx:260-262,943-1615.
public struct SettingsMemoryRouteView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsMemoryRouteViewModel
    let canOpen: @MainActor (SettingsRouteName) -> Bool
    let onOpen: @MainActor (SettingsRouteRequest) -> Void
    let machines: (@MainActor () -> [SettingsMachineRecord])?

    public init(model: SettingsMemoryRouteViewModel, canOpen: @escaping @MainActor (SettingsRouteName) -> Bool,
                onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void,
                machines: (@MainActor () -> [SettingsMachineRecord])? = nil) {
        self.model = model
        self.canOpen = canOpen
        self.onOpen = onOpen
        self.machines = machines
    }

    public var body: some View {
        snapshotContent
            .task { await model.load() }
            .onChange(of: machines?() ?? model.machines) { _, updated in
                Task { await model.updateMachines(updated) }
            }
            .onDisappear { model.stop() }
    }

    /// The stable page content is also used by the opt-in snapshot harness.
    var snapshotContent: some View {
        SettingsInsetList(title: "Memory") {
            switch model.state {
            case .chooser:
                chooserContent
            case .invalidLink:
                Text("This memory link is invalid. Open Memory from Settings.")
                    .listRowBackground(palette.groupedCard.color)
            case .offline:
                offlineContent
            case .unsupported:
                unsupportedContent
            case .noPermission:
                Section {
                    Text("This connection does not have permission to manage memory.")
                        .listRowBackground(palette.groupedCard.color)
                }
            case .loading:
                ProgressView("Loading memory from \(model.deviceLabel)…")
                    .listRowBackground(palette.groupedCard.color)
            case .failure:
                failureContent
            case .connected:
                connectedContent
            case .legacyConnected:
                if let legacy = model.legacy {
                    SettingsMemoryLegacyContentView(model: legacy)
                }
            }
        }
        .sheet(isPresented: Binding(
            get: { activeLegacyEditor != nil },
            set: { if !$0 { dismissLegacyEditor() } }
        )) {
            if let editor = activeLegacyEditor {
                NavigationStack {
                    SettingsMemoryEditorView(model: editor)
                }
            }
        }
        .sheet(item: Binding(
            get: { model.v2.forgetTarget },
            set: { model.v2.forgetTarget = $0 }
        )) { target in
            forgetConfirmationSheet(target: target)
        }
        .alert(
            model.interruptedUndoAlert?.title ?? "",
            isPresented: Binding(
                get: { model.interruptedUndoAlert != nil },
                set: { if !$0 { model.dismissInterruptedUndoAlert() } }
            )
        ) {
            Button("OK", role: .cancel) { model.dismissInterruptedUndoAlert() }
        } message: {
            Text(model.interruptedUndoAlert?.message ?? "")
        }
        .alert(
            "Reset \(model.v2.resetBotTarget ?? "")'s memory?",
            isPresented: Binding(
                get: { model.v2.resetBotTarget != nil },
                set: { if !$0 { model.v2.resetBotTarget = nil } }
            )
        ) {
            Button("Cancel", role: .cancel) { model.v2.resetBotTarget = nil }
            Button("Reset bot memory", role: .destructive) {
                Task { await model.v2.confirmResetBotMemory() }
            }
        } message: {
            let name = model.v2.resetBotTarget ?? ""
            Text("Wipes \(name)'s MEMORY.md, bot-scoped episodic and semantic memory records, search index entries, and live injected memory.\n\nKeeps bot configuration, instructions, routines, shared global memory, other bots' memory, and your chat transcript.")
        }
    }

    private var chooserContent: some View {
        Section {
            ForEach(model.chooserMachines) { machine in
                Button { onOpen(SettingsMemoryRouteActions.openMemory(environmentID: machine.id)) } label: {
                    Label("Memory · \(machine.label)", systemImage: "book")
                }
                .listRowBackground(palette.groupedCard.color)
            }
            if let message = model.errorMessage {
                Text(message)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.groupedCard.color)
                Button("Try again") { Task { await model.load() } }
                    .listRowBackground(palette.groupedCard.color)
            }
        } header: {
            Text("Choose the environment whose memory you want to manage.")
        } footer: {
            Text("Missing an environment? Connect it or update its server to use Memory.")
        }
    }

    @ViewBuilder
    private var offlineContent: some View {
        Section {
            Text("Reconnect this environment to manage its memory.")
                .listRowBackground(palette.groupedCard.color)
            if let notice = model.v2.notice {
                Text(notice)
                    .font(.footnote)
                    .foregroundStyle(palette.foreground.color)
                    .listRowBackground(palette.groupedCard.color)
            }
            if model.showsOfflineConnectionActions {
                ForEach(SettingsMemoryRouteActions.offline(environmentID: model.environmentID, canOpen: canOpen)) { action in
                    Button { onOpen(action.request) } label: {
                        Label(action.title, systemImage: "desktopcomputer")
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
            }
        }
        if model.v2.undo != nil {
            undoSection
        } else if let queued = model.offlineQueuedUndo {
            let name = SettingsMemoryV2Helpers.fileDisplayName(for: queued.path)
            Section {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 12) {
                        Text("Will restore \(name) when reconnected")
                            .font(.footnote)
                            .foregroundStyle(palette.foreground.color)
                        Spacer(minLength: 8)
                        Button("Cancel") { model.cancelOfflineQueuedUndo() }
                            .buttonStyle(.settingsRowAction)
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .disabled(model.offlineUndoBusy)
                    }
                    if model.offlineUndoCancelError {
                        Text("Could not cancel the restore. Please try again.")
                            .font(.footnote)
                            .foregroundStyle(palette.foreground.color)
                    }
                }
                .listRowBackground(palette.groupedCard.color)
            }
        }
    }

    private var activeLegacyEditor: SettingsMemoryEditorViewModel? {
        model.legacy?.detail?.activeEditor ?? model.legacy?.creatingEditor
    }

    private func dismissLegacyEditor() {
        if model.legacy?.detail?.activeEditor != nil {
            model.legacy?.detail?.closeEditor()
        } else if let editor = model.legacy?.creatingEditor {
            editor.discardAndClose()
        }
    }

    private var unsupportedContent: some View {
        Section {
            Text("Update this environment's server and reconnect to use Memory.")
                .listRowBackground(palette.groupedCard.color)
            ForEach(SettingsMemoryRouteActions.offline(environmentID: model.environmentID, canOpen: canOpen)) { action in
                Button { onOpen(action.request) } label: {
                    Label(action.title, systemImage: "desktopcomputer")
                }
                .listRowBackground(palette.groupedCard.color)
            }
        }
    }

    private var failureContent: some View {
        Section {
            Text("Memory could not be loaded from \(model.deviceLabel)")
                .font(.headline)
                .listRowBackground(palette.groupedCard.color)
            if let message = model.errorMessage {
                Text(message)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.groupedCard.color)
            }
            Button("Try again") { Task { await model.load() } }
                .listRowBackground(palette.groupedCard.color)
        }
    }

    @ViewBuilder
    private var connectedContent: some View {
        if let message = model.errorMessage {
            Section {
                Text(message)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.groupedCard.color)
                Button("Try again") { model.stop(); Task { await model.load() } }
                    .listRowBackground(palette.groupedCard.color)
            }
        }
        if model.showsTabs {
            Section {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Memory · \(model.deviceLabel)")
                        .font(.title3.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text("Plain Markdown files that GOAT remembers across conversations.")
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .listRowBackground(palette.groupedCard.color)

                if model.v2.snapshot != nil {
                    Picker("Memory", selection: $model.selectedTab) {
                        ForEach(SettingsMemoryRouteViewModel.Tab.allCases) { tab in
                            Text(tab.rawValue).tag(tab)
                        }
                    }
                    .pickerStyle(.segmented)
                    .listRowBackground(palette.groupedCard.color)
                }
            }

            if model.v2.snapshot == nil {
                Section("Memory is unavailable") {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("This device did not provide a memory snapshot.")
                            .font(.body)
                            .foregroundStyle(palette.foreground.color)
                        Text("Reconnect the device and try again.")
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
            } else {
            if let notice = model.v2.notice {
                Section {
                    HStack(spacing: 8) {
                        Text(notice)
                            .font(.footnote)
                            .foregroundStyle(palette.foreground.color)
                        Spacer(minLength: 8)
                        Button("Dismiss") { model.v2.notice = nil }
                            .buttonStyle(.settingsRowAction)
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .accessibilityLabel("Dismiss notice")
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
            }

            undoSection

            switch model.selectedTab {
            case .overview:
                SettingsMemoryOverviewTab(model: model.v2)
            case .history:
                SettingsMemoryHistoryTab(model: model.v2)
            case .configure:
                SettingsMemoryConfigureTab(model: model.v2)
            }
            }
        }
    }

    @ViewBuilder
    private var undoSection: some View {
        if let undo = model.v2.undo {
            let name = SettingsMemoryV2Helpers.fileDisplayName(for: undo.path)
            let machine = model.deviceLabel.isEmpty ? "your computer" : model.deviceLabel
            Section {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 12) {
                        Text(undo.queued && !undo.failed
                            ? "Will restore \(name) when reconnected"
                            : "Removed \(name)")
                            .font(.footnote)
                            .foregroundStyle(palette.foreground.color)
                        Spacer(minLength: 8)
                        Button(undo.failed ? "Try again" : (undo.queued ? "Cancel" : "Undo")) {
                            if undo.queued && !undo.failed {
                                model.v2.cancelQueuedUndo()
                            } else {
                                Task { await model.v2.performUndo() }
                            }
                        }
                        .buttonStyle(.settingsRowAction)
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                        .disabled(model.v2.undoBusy || model.v2.removing)

                        if undo.queued && undo.failed {
                            Button("Cancel") { model.v2.cancelQueuedUndo() }
                                .buttonStyle(.settingsRowAction)
                                .font(.footnote.weight(.medium))
                                .foregroundStyle(palette.foreground.color)
                                .disabled(model.v2.undoBusy || model.v2.removing)
                        }
                    }
                    if undo.failed {
                        Text("Could not restore this file. Please try again.")
                            .font(.footnote)
                            .foregroundStyle(palette.foreground.color)
                    }
                    if !undo.queued {
                        Text("To restore it later, open GOAT on \(machine).")
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                .listRowBackground(palette.groupedCard.color)
            }
        }
    }

    private func forgetConfirmationSheet(target: SettingsMemoryV2FileItem) -> some View {
        let synced = model.v2.snapshot?.syncedDeviceCount ?? 0
        let total = model.v2.snapshot?.totalDeviceCount ?? 1
        let hasGitDir = model.v2.snapshot?.hasGitDir ?? false
        return NavigationStack {
            SettingsInsetList(title: "Permanent Forget") {
                Section {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Permanently forget this memory file?")
                            .font(.headline)
                            .foregroundStyle(palette.foreground.color)
                        Text("Removes the file, scrubs its history versions, clears it from search, and prevents it from returning.")
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                        Text("Purge scope: 1 file, \(target.historyVersionCount) history versions, search index, and \(synced)/\(total) synced devices.")
                            .font(.footnote)
                            .monospacedDigit()
                            .foregroundStyle(palette.foreground.color)
                        if hasGitDir {
                            Text("A .git folder was detected inside your memory directory. Git commit history may still keep removed text until cleaned separately.")
                                .font(.footnote)
                                .foregroundStyle(palette.danger.color)
                        }
                        Text("Permanent forget always works, even when memory storage is full.")
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .listRowBackground(palette.groupedCard.color)

                    Button {
                        model.v2.forgetTarget = nil
                    } label: {
                        Label("Cancel", systemImage: "xmark")
                    }
                    .listRowBackground(palette.groupedCard.color)

                    Button(role: .destructive) {
                        Task { await model.v2.confirmPermanentForget() }
                    } label: {
                        Label("Permanent Forget", systemImage: "exclamationmark.triangle")
                            .foregroundStyle(palette.danger.color)
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
            }
        }
        .presentationDetents([.medium])
    }
}

extension SettingsPageDestinations {
    @MainActor public static func memoryBuilders(_ context: SettingsPageContext) -> [SettingsRouteName: Builder] {
        [.settingsMemory: { request, open in
            AnyView(SettingsStatefulPage(SettingsMemoryRouteViewModel(params: request.params, machines: context.machines(), client: context.client)) {
                SettingsMemoryRouteView(model: $0, canOpen: context.canOpenExternal, onOpen: open, machines: context.machines)
            })
        }]
    }
}
