import SwiftUI

/// apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:198-475 and MemoryV2Screen.tsx:260-262,943-1615.
public struct SettingsMemoryRouteView: View {
    @Environment(\.goatPalette) private var palette
    @State private var showsNewPage = false
    @State private var pendingPage: SettingsMemoryNewPageSheet.Request?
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
        SettingsInsetList(title: GoatL10n.sourceText("Memory")) {
            switch model.state {
            case .chooser:
                chooserContent
            case .invalidLink:
                Text(GoatL10n.sourceText("This memory link is invalid. Open Memory from Settings."))
                    .listRowBackground(palette.groupedCard.color)
            case .offline:
                offlineContent
            case .unsupported:
                unsupportedContent
            case .noPermission:
                Section {
                    Text(GoatL10n.sourceText("This connection does not have permission to manage memory."))
                        .listRowBackground(palette.groupedCard.color)
                }
            case .loading:
                ProgressView(GoatL10n.sourceText("Loading memory from \(model.deviceLabel)…"))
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
            get: { model.activeLegacyEditor != nil },
            set: { if !$0 { _ = model.requestDismissLegacyEditor() } }
        )) {
            if let editor = model.activeLegacyEditor {
                NavigationStack {
                    SettingsMemoryEditorView(model: editor)
                }
                .interactiveDismissDisabled(editor.blocksInteractiveDismiss)
            }
        }
        .sheet(item: Binding(
            get: { model.v2.forgetTarget },
            set: { model.v2.forgetTarget = $0 }
        )) { target in
            forgetConfirmationSheet(target: target)
        }
        .sheet(item: Binding(
            get: { model.v2.fileEditor },
            set: { model.v2.fileEditor = $0 }
        )) { editor in
            NavigationStack {
                SettingsMemoryFileEditorSheet(model: editor) { model.v2.fileEditor = nil }
            }
        }
        .alert(
            model.interruptedUndoAlert?.title ?? "",
            isPresented: Binding(
                get: { model.interruptedUndoAlert != nil },
                set: { if !$0 { model.dismissInterruptedUndoAlert() } }
            )
        ) {
            Button(GoatL10n.sourceText("OK"), role: .cancel) { model.dismissInterruptedUndoAlert() }
        } message: {
            Text(model.interruptedUndoAlert?.message ?? "")
        }
        .alert(
            GoatL10n.sourceText("Reset \(model.v2.resetBotTarget ?? "")'s memory?"),
            isPresented: Binding(
                get: { model.v2.resetBotTarget != nil },
                set: { if !$0 { model.v2.resetBotTarget = nil } }
            ),
            presenting: model.v2.resetBotTarget
        ) { botID in
            Button(GoatL10n.sourceText("Cancel"), role: .cancel) { model.v2.resetBotTarget = nil }
            Button(GoatL10n.sourceText("Reset bot memory"), role: .destructive) {
                Task { await model.v2.confirmResetBotMemory(botID) }
            }
        } message: { name in
            Text(GoatL10n.sourceText("Wipes \(name)'s MEMORY.md, bot-scoped episodic and semantic memory records, search index entries, and live injected memory.\n\nKeeps bot configuration, instructions, routines, shared global memory, other bots' memory, and your chat transcript."))
        }
        // The editor is a sheet too, so it opens once this one is gone.
        .sheet(isPresented: $showsNewPage, onDismiss: openPendingPage) {
            SettingsMemoryNewPageSheet(exists: model.v2.hasFile) { pendingPage = $0 }
        }
    }

    private func openPendingPage() {
        guard let page = pendingPage else { return }
        pendingPage = nil
        model.v2.beginCreatingPage(folder: page.folder, name: page.name)
    }

    private var chooserContent: some View {
        Section {
            ForEach(model.chooserMachines) { machine in
                Button { onOpen(SettingsMemoryRouteActions.openMemory(environmentID: machine.id)) } label: {
                    Label(GoatL10n.sourceText("Memory · \(machine.label)"), systemImage: "book")
                }
                .listRowBackground(palette.groupedCard.color)
            }
            if let message = model.errorMessage {
                Text(message)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.groupedCard.color)
                Button(GoatL10n.sourceText("Try again")) { Task { await model.load() } }
                    .listRowBackground(palette.groupedCard.color)
            }
        } header: {
            Text(GoatL10n.sourceText("Choose the environment whose memory you want to manage."))
        } footer: {
            Text(GoatL10n.sourceText("Missing an environment? Connect it or update its server to use Memory."))
        }
    }

    @ViewBuilder
    private var offlineContent: some View {
        Section {
            Text(GoatL10n.sourceText("Reconnect this environment to manage its memory."))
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
                        Text(GoatL10n.sourceText("Will restore \(name) when reconnected"))
                            .font(.footnote)
                            .foregroundStyle(palette.foreground.color)
                        Spacer(minLength: 8)
                        Button(GoatL10n.sourceText("Cancel")) { model.cancelOfflineQueuedUndo() }
                            .buttonStyle(.settingsRowAction)
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .disabled(model.offlineUndoBusy)
                    }
                    if model.offlineUndoCancelError {
                        Text(GoatL10n.sourceText("Could not cancel the restore. Please try again."))
                            .font(.footnote)
                            .foregroundStyle(palette.foreground.color)
                    }
                }
                .listRowBackground(palette.groupedCard.color)
            }
        }
    }

    private var unsupportedContent: some View {
        Section {
            Text(GoatL10n.sourceText("Update this environment's server and reconnect to use Memory."))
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
            Text(GoatL10n.sourceText("Memory could not be loaded from \(model.deviceLabel)"))
                .font(.headline)
                .listRowBackground(palette.groupedCard.color)
            if let message = model.errorMessage {
                Text(message)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.groupedCard.color)
            }
            Button(GoatL10n.sourceText("Try again")) { Task { await model.load() } }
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
                Button(GoatL10n.sourceText("Try again")) { model.stop(); Task { await model.load() } }
                    .listRowBackground(palette.groupedCard.color)
            }
        }
        if model.showsTabs {
            Section {
                VStack(alignment: .leading, spacing: 4) {
                    Text(GoatL10n.sourceText("Memory · \(model.deviceLabel)"))
                        .font(.title3.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text(GoatL10n.sourceText("Plain Markdown files that GOAT remembers across conversations."))
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .listRowBackground(palette.groupedCard.color)

                if model.v2.snapshot != nil {
                    Picker(GoatL10n.sourceText("Memory"), selection: $model.selectedTab) {
                        ForEach(SettingsMemoryRouteViewModel.Tab.allCases) { tab in
                            Text(tab.title).tag(tab)
                        }
                    }
                    .pickerStyle(.segmented)
                    .listRowBackground(palette.groupedCard.color)
                }
            }

            if model.v2.snapshot == nil {
                Section(GoatL10n.sourceText("Memory is unavailable")) {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(GoatL10n.sourceText("This device did not provide a memory snapshot."))
                            .font(.body)
                            .foregroundStyle(palette.foreground.color)
                        Text(GoatL10n.sourceText("Reconnect the device and try again."))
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
                        Button(GoatL10n.sourceText("Dismiss")) { model.v2.notice = nil }
                            .buttonStyle(.settingsRowAction)
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .accessibilityLabel(GoatL10n.sourceText("Dismiss notice"))
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
            }

            undoSection

            switch model.selectedTab {
            case .overview:
                SettingsMemoryOverviewTab(model: model.v2) { showsNewPage = true }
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
            let machine = model.deviceLabel.isEmpty ? GoatL10n.sourceText("your computer") : model.deviceLabel
            Section {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 12) {
                        Text(undo.queued && !undo.failed
                            ? GoatL10n.sourceText("Will restore \(name) when reconnected")
                            : GoatL10n.sourceText("Removed \(name)"))
                            .font(.footnote)
                            .foregroundStyle(palette.foreground.color)
                        Spacer(minLength: 8)
                        Button(undo.failed ? GoatL10n.sourceText("Try again") : (undo.queued ? GoatL10n.sourceText("Cancel") : GoatL10n.sourceText("Undo"))) {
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
                            Button(GoatL10n.sourceText("Cancel")) { model.v2.cancelQueuedUndo() }
                                .buttonStyle(.settingsRowAction)
                                .font(.footnote.weight(.medium))
                                .foregroundStyle(palette.foreground.color)
                                .disabled(model.v2.undoBusy || model.v2.removing)
                        }
                    }
                    if undo.failed {
                        Text(GoatL10n.sourceText("Could not restore this file. Please try again."))
                            .font(.footnote)
                            .foregroundStyle(palette.foreground.color)
                    }
                    if !undo.queued {
                        Text(GoatL10n.sourceText("To restore it later, open GOAT on \(machine)."))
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
            SettingsInsetList(title: GoatL10n.sourceText("Permanent Forget")) {
                Section {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(GoatL10n.sourceText("Permanently forget this memory file?"))
                            .font(.headline)
                            .foregroundStyle(palette.foreground.color)
                        Text(GoatL10n.sourceText("Removes the file, scrubs its history versions, clears it from search, and prevents it from returning."))
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                        Text(GoatL10n.sourceText("Purge scope: 1 file, \(target.historyVersionCount.formatted()) history versions, search index, and \(synced)/\(total) synced devices."))
                            .font(.footnote)
                            .monospacedDigit()
                            .foregroundStyle(palette.foreground.color)
                        if hasGitDir {
                            Text(GoatL10n.sourceText("A .git folder was detected inside your memory directory. Git commit history may still keep removed text until cleaned separately."))
                                .font(.footnote)
                                .foregroundStyle(palette.danger.color)
                        }
                        Text(GoatL10n.sourceText("Permanent forget always works, even when memory storage is full."))
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .listRowBackground(palette.groupedCard.color)

                    Button {
                        model.v2.forgetTarget = nil
                    } label: {
                        Label(GoatL10n.sourceText("Cancel"), systemImage: "xmark")
                    }
                    .listRowBackground(palette.groupedCard.color)

                    Button(role: .destructive) {
                        Task { await model.v2.confirmPermanentForget() }
                    } label: {
                        Label(GoatL10n.sourceText("Permanent Forget"), systemImage: "exclamationmark.triangle")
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
