import SwiftUI

/// Native SwiftUI views for the legacy Memory route (`MemoryConnected`, `MemoryBrowser`, `MemoryDetails`).
/// RN truth: origin/goat2 apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:506-1974.
public struct SettingsMemoryLegacyContentView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsMemoryLegacyViewModel

    public init(model: SettingsMemoryLegacyViewModel) {
        self.model = model
    }

    public var body: some View {
        // SettingsMemoryRouteScreen.tsx:599-607: gate detail and browser rendering on read access (showsBrowser).
        if let detail = model.presentedDetail {
            SettingsMemoryLegacyDetailContentView(model: detail)
        } else {
            if let error = model.statusError {
                Section {
                    SettingsMemoryInlineCopy(error)
                }
            }
            if model.showsBrowser {
                browserSections
            } else {
                fallbackSections
            }
        }
    }

    @ViewBuilder
    private var fallbackSections: some View {
        SettingsMemoryGenerationSectionView(model: model.generation)
        statusRowsSection
        SettingsMemorySyncDiagnosticsView(model: model.syncDiagnostics)
        SettingsMemorySharingSectionView(model: model.sharing)
        Section(GoatL10n.sourceText("Memories")) {
            SettingsMemoryInlineCopy(model.unavailableMemoriesMessage)
            if model.statusError != nil {
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Retry memory status"), symbol: "arrow.clockwise") {
                    Task { await model.refreshSyncStatus() }
                }
            }
        }
    }

    @ViewBuilder
    private var browserSections: some View {
        SettingsMemoryGenerationSectionView(model: model.generation)
        SettingsMemorySharingSectionView(model: model.sharing)
        statusRowsSection
        SettingsMemorySyncDiagnosticsView(model: model.syncDiagnostics)
        scopePickerSection
        importScopeSection
        if let projectSettings = model.projectSettings, let picker = model.bindingProjectPicker {
            SettingsMemoryProjectSettingsView(model: projectSettings, pickerModel: picker)
        }
        if let importSettings = model.importSettings {
            SettingsMemoryImportSectionView(model: importSettings)
        }
        if let suggestions = model.suggestions {
            SettingsMemorySuggestionsView(model: suggestions)
        }
        memoriesListSection
    }

    @ViewBuilder
    private var statusRowsSection: some View {
        if !model.statusRows.isEmpty {
            Section(GoatL10n.sourceText("Memory status")) {
                ForEach(Array(model.statusRows.enumerated()), id: \.offset) { _, label in
                    SettingsMemoryInlineCopy(label)
                }
            }
        }
    }

    private var scopePickerSection: some View {
        Section(GoatL10n.sourceText("Memory scope")) {
            Menu {
                Button(GoatL10n.sourceText("User")) { Task { await model.chooseScope(.user) } }
                if model.paramThreadRef != nil {
                    Button(GoatL10n.sourceText("Thread")) { Task { await model.chooseScope(.thread) } }
                        .disabled(!model.canSelectThreadScope)
                }
                ForEach(model.projects) { project in
                    Button(project.title) { Task { await model.chooseScope(.project(project.id)) } }
                        .disabled(!model.permissions.canWrite)
                }
            } label: {
                HStack {
                    Label(GoatL10n.sourceText("Memory scope"), systemImage: "book")
                        .foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 8)
                    Text(model.scopeSelectionLabel)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            .listRowBackground(palette.groupedCard.color)

            if !model.permissions.canWrite && !model.projects.isEmpty {
                SettingsMemoryInlineCopy(GoatL10n.sourceText("Project scope requires memory write permission to look up its shared key."))
            }
            if let error = model.scopeError {
                SettingsMemoryInlineCopy(error)
            } else if model.browseScope == nil {
                SettingsMemoryInlineCopy(GoatL10n.sourceText("Loading project memory scope"))
            }
        }
    }

    private var importScopeSection: some View {
        Section(GoatL10n.sourceText("Import scope")) {
            SettingsMemoryInlineCopy(GoatL10n.sourceText("Select a scope for imports. Existing memories keep their scope."))
            ForEach(SettingsMemoryLegacyViewModel.ImportScopeKind.allCases) { kind in
                let disabled: Bool = switch kind {
                case .user: false
                case .project: !model.canSelectProjectImportScope
                case .thread: !model.canSelectThreadImportScope
                }
                SettingsSymbolToggle(
                    symbol: "tray.and.arrow.down",
                    label: kind.label,
                    isOn: Binding(
                        get: { model.importScopeKind == kind },
                        set: { model.setImportScopeKind($0 ? kind : nil) }
                    )
                )
                .disabled(disabled)
            }
            if let title = model.selectedProjectTitle {
                SettingsMemoryInlineCopy(title)
            } else {
                SettingsMemoryInlineCopy(GoatL10n.sourceText("No project selected. User scope is available; select a project for project scope."))
            }
            SettingsMemoryProjectPickerView(
                model: model.projectPicker,
                label: GoatL10n.sourceText("Choose project…"),
                candidateLabel: { GoatL10n.sourceText("Select project: \($0)") }
            )
            if model.projectRef != nil {
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Clear selected project"), symbol: "xmark.circle") {
                    model.clearSelectedProject()
                }
            }
        }
    }

    private var memoriesListSection: some View {
        Section(GoatL10n.sourceText("Memories")) {
            if !model.memoryEnabled {
                SettingsMemoryInlineCopy(GoatL10n.sourceText("Saved memories stay. Turn on memory to save new memories."))
            }
            if let notice = model.notice {
                SettingsMemoryInlineCopy(notice)
            }
            if let page = model.page, !page.items.isEmpty,
               let message = SettingsMemoryLegacyPresentation.pageMessage(for: page, searching: !model.activeSearch.isEmpty) {
                SettingsMemoryInlineCopy(message)
            }
            SettingsMemoryOriginPickerView(
                environmentID: model.environmentID,
                conversations: model.threads,
                origin: model.originFilter,
                fromLink: model.paramThreadRef,
                onChange: { origin in Task { await model.setOriginFilter(origin) } }
            )
            if let batch = model.batch {
                SettingsMemoryBatchControlsView(batch: batch, moveModel: model.batchMoveModel)
            }
            SettingsMemoryField(label: GoatL10n.sourceText("Search memory"), text: $model.query)
            SettingsMemoryActionRow(label: GoatL10n.sourceText("Search"), symbol: "magnifyingglass") {
                Task { await model.submitSearch() }
            }
            if !model.query.isEmpty || !model.activeSearch.isEmpty {
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Clear"), symbol: "xmark") {
                    Task { await model.clearSearch() }
                }
            }
            SettingsSymbolToggle(
                symbol: "exclamationmark.shield",
                label: GoatL10n.sourceText("Include quarantined"),
                subtitle: model.activeSearch.isEmpty ? nil : GoatL10n.sourceText("Quarantined memories are excluded from search."),
                isOn: Binding(
                    get: { model.activeSearch.isEmpty ? model.includeQuarantined : false },
                    set: { value in Task { await model.setIncludeQuarantined(value) } }
                )
            )
            .disabled(!model.activeSearch.isEmpty)

            SettingsMemoryActionRow(
                label: GoatL10n.sourceText("Remember something"),
                symbol: "plus",
                disabled: !model.permissions.canWrite || !model.memoryEnabled || model.browseScope == nil
            ) {
                model.beginCreate()
            }

            if let page = model.page, !page.items.isEmpty {
                ForEach(page.items, id: \.memoryId) { item in
                    if let batch = model.batch, batch.selecting {
                        SettingsMemoryBatchSelectionRow(batch: batch, memoryID: item.memoryId, item: item)
                    } else {
                        legacyListRow(item)
                    }
                }
            } else {
                let emptyCopy: String = if let error = model.pageError {
                    error
                } else if let page = model.page,
                          let msg = SettingsMemoryLegacyPresentation.pageMessage(for: page, searching: !model.activeSearch.isEmpty) {
                    msg
                } else {
                    GoatL10n.sourceText("Waiting for memory access or fresh data. Refresh to try again.")
                }
                SettingsMemoryInlineCopy(emptyCopy)
            }

            if model.page == nil || model.pageError != nil {
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Refresh memories"), symbol: "arrow.clockwise") {
                    Task { await model.loadPage() }
                }
            }
            if model.page?.nextCursor != nil {
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Next page"), symbol: "chevron.right") {
                    Task { await model.nextPage() }
                }
            }
            if model.cursor != nil {
                SettingsMemoryActionRow(label: GoatL10n.sourceText("First page"), symbol: "chevron.left.2") {
                    Task { await model.firstPage() }
                }
            }
        }
    }

    private func legacyListRow(_ item: GoatCoreLegacyMemoryItem) -> some View {
        let preview: String = if item.status == "active", let text = item.payload?.text {
            SettingsMemoryLegacyPresentation.preview(for: text)
        } else if item.status == "forgotten" {
            GoatL10n.sourceText("Forgotten memory")
        } else {
            GoatL10n.sourceText("Conflicting memory")
        }
        let presented = SettingsMemoryLegacyPresentation.presentItem(item)
        return Button {
            Task { await model.openMemory(item.memoryId) }
        } label: {
            VStack(alignment: .leading, spacing: 4) {
                Text(preview)
                    .font(.body)
                    .foregroundStyle(item.status == "forgotten" ? palette.foregroundMuted.color : palette.foreground.color)
                if item.status == "forgotten" {
                    Text(GoatL10n.sourceText("The memory body has been removed."))
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                Text(presented.label + (presented.syncLabel.map { " · \($0)" } ?? ""))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                SettingsMemoryProvenanceBadge(item: item)
            }
        }
        .accessibilityLabel(GoatL10n.sourceText("Open memory: \(preview)"))
        .listRowBackground(palette.groupedCard.color)
    }
}

/// Port of MemoryDetails (SettingsMemoryRouteScreen.tsx:1229-1639).
public struct SettingsMemoryLegacyDetailContentView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsMemoryLegacyDetailViewModel

    public init(model: SettingsMemoryLegacyDetailViewModel) {
        self.model = model
    }

    public var body: some View {
        Section(GoatL10n.sourceText("Memory details")) {
            SettingsMemoryActionRow(label: GoatL10n.sourceText("Back to memories"), symbol: "chevron.left") {
                model.close()
            }
            if let notice = model.notice { SettingsMemoryInlineCopy(notice) }
            if let sessionNotice = model.editSession.notice { SettingsMemoryInlineCopy(sessionNotice) }
            SettingsMemoryEditRecoveryView(
                session: model.editSession,
                item: model.item,
                canWrite: model.permissions.canWrite && model.memoryEnabled,
                refresh: { Task { await model.load() } }
            )
            if let item = model.item {
                let presented = SettingsMemoryLegacyPresentation.presentItem(item)
                let summary = presented.label
                    + (presented.syncLabel.map { " · \($0)" } ?? "")
                    + (presented.cleanupLabel.map { " · \($0)" } ?? "")
                SettingsMemoryInlineCopy(summary)
                SettingsMemoryProvenanceBadge(item: item)
                if item.status == "active", let payload = item.payload, let revision = item.revision {
                    Text(payload.text)
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                        .textSelection(.enabled)
                        .listRowBackground(palette.groupedCard.color)
                    let provider = revision.provenance.provider ?? GoatL10n.sourceText("User")
                    let device = model.deviceName(for: revision.provenance.environmentId)
                    SettingsMemoryInlineCopy(GoatL10n.sourceText("Source: \(provider) · \(device)"))
                    SettingsMemoryActionRow(label: GoatL10n.sourceText("Edit"), symbol: "pencil", disabled: !model.canEdit) {
                        model.beginEdit()
                    }
                    ForEach(Array(payload.evidence.enumerated()), id: \.offset) { _, evidence in
                        if let sourceThread = evidence.sourceThread, !evidence.messageIds.isEmpty {
                            let label = GoatL10n.sourceText("Read original on \(model.deviceName(for: sourceThread.environmentId))")
                            SettingsMemoryActionRow(label: label, symbol: "doc.text", disabled: !model.canReadOriginal) {
                                Task { await model.openSource(for: evidence) }
                            }
                        }
                    }
                }
            } else {
                if model.loadFailed || model.gapNotice == nil {
                    SettingsMemoryInlineCopy(
                        model.loadFailed ? GoatL10n.sourceText("Could not load this memory.") : GoatL10n.sourceText("Memory unavailable or awaiting fresh access.")
                    )
                } else if let line = model.gapNotice?.line {
                    SettingsMemoryInlineCopy(line)
                }
                if model.gapNotice?.showAgain == true {
                    SettingsMemoryActionRow(label: GoatL10n.sourceText("Show again"), symbol: "eye") { model.showAgain() }
                }
            }
            if let move = model.moveModel {
                SettingsMemoryMoveControlView(model: move)
            }
            if model.item != nil && !model.forgetRetry {
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Forget"), symbol: "trash", disabled: !model.canForget, destructive: true) {
                    model.confirmForget = true
                }
            }
            if model.forgetPending { SettingsMemoryInlineCopy(GoatL10n.sourceText("Forget request pending.")) }
            if model.forgetRetry {
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Retry forget request"), symbol: "arrow.clockwise", disabled: !model.permissions.canWrite || model.forgetPending) {
                    Task { await model.performForget() }
                }
            }
            SettingsMemoryActionRow(label: GoatL10n.sourceText("Refresh details"), symbol: "arrow.clockwise") {
                Task { await model.load() }
            }
        }
        .modifier(SettingsMemoryConfirmationModifier(
            title: GoatL10n.sourceText("Forget this memory?"),
            message: GoatL10n.sourceText("Forget this memory and its derived content?")
                + ((model.item?.status == "active" && (model.item?.payload?.evidence.contains(where: { $0.origin == "import" }) ?? false))
                    ? " \(SettingsMemoryLegacyPresentation.forgetImportNotice)" : ""),
            confirmLabel: GoatL10n.sourceText("Confirm forget"),
            isPresented: $model.confirmForget,
            onConfirm: { Task { await model.performForget() } }
        ))

        if model.sourceInput != nil && model.item != nil {
            Section(GoatL10n.sourceTextInContext("memory", "Original")) {
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Close original"), symbol: "xmark") { model.closeSource() }
                SettingsMemoryInlineCopy(
                    model.sourcePage.map { $0.messages.map(\.text).joined(separator: "\n\n") }
                        ?? GoatL10n.sourceText("Original unavailable. Check source permissions and the owner's connection.")
                )
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Refresh original"), symbol: "arrow.clockwise") {
                    Task { await model.refreshSource() }
                }
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Next original page"), symbol: "chevron.right", disabled: model.sourcePage?.nextCursor == nil) {
                    Task { await model.nextSourcePage() }
                }
            }
        }

        historySection
    }

    private var historySection: some View {
        Section(GoatL10n.sourceText("History")) {
            if let item = model.item, let history = model.history {
                ForEach(history.revisions, id: \.revision.revisionId) { pair in
                    let num = model.originalNumber(for: pair.revision.revisionId)
                    let time = SettingsMemoryLegacyPresentation.formatTime(pair.revision.createdAtUtc)
                    let provider = pair.revision.provenance.provider ?? GoatL10n.sourceText("User")
                    let isOriginal = history.resolutions.contains { $0.resolution.inputRevisionIds.contains(pair.revision.revisionId) }
                    SettingsMemoryInlineCopy(isOriginal ? GoatL10n.sourceText("Original \(num) · \(time) · \(provider)") : GoatL10n.sourceText("Version \(num) · \(time) · \(provider)"))
                    SettingsMemoryInlineCopy(pair.payload?.text ?? GoatL10n.sourceText("Original unavailable"))
                }
                ForEach(history.resolutions, id: \.resolution.resolutionId) { entry in
                    let view = SettingsMemoryLegacyPresentation.presentResolution(entry)
                    SettingsMemoryInlineCopy(model.resolutionHeading(for: entry))
                    SettingsMemoryInlineCopy(
                        GoatL10n.sourceText("Applied: \(SettingsMemoryLegacyPresentation.formatTime(view.appliedAtUtc)) · Revert deadline: \(SettingsMemoryLegacyPresentation.formatTime(view.revertDeadlineUtc))")
                    )
                    SettingsMemoryInlineCopy(entry.payload?.judgment ?? GoatL10n.sourceText("Judgment unavailable"))
                    if item.status == "active", model.memoryEnabled,
                       item.revision?.revisionId == entry.resolution.resultRevisionId,
                       entry.resolution.revertsResolutionId == nil {
                        revertControls(item: item, entry: entry, history: history)
                    }
                }
            }
            ForEach(model.history?.revertResults ?? [], id: \.operationId) { value in
                SettingsMemoryInlineCopy(SettingsMemoryLegacyPresentation.revertResultLabel(value))
            }
            ForEach(model.history?.reports ?? [], id: \.reportId) { report in
                let attempts = report.automaticAttempts.map(String.init) ?? GoatL10n.sourceText("Unknown")
                SettingsMemoryInlineCopy(GoatL10n.sourceText("\(SettingsMemoryLegacyPresentation.reportLabel(report)) · Automatic attempts: \(attempts)"))
            }
            if !model.exhaustedReports.isEmpty {
                SettingsMemoryInlineCopy(
                    GoatL10n.sourceText("Select up to 32 exhausted failed reports. Resetting attempts lets the delivery worker try again; it does not generate a new report.")
                )
                ForEach(Array(model.exhaustedReports.enumerated()), id: \.element.reportId) { index, report in
                    let selected = model.selectedReportIDs.contains(report.reportId)
                    SettingsSymbolToggle(
                        symbol: "checkmark.circle",
                        label: GoatL10n.sourceText("Select exhausted report \(index + 1)"),
                        isOn: Binding(get: { selected }, set: { _ in model.toggleReportSelection(report.reportId) })
                    )
                    .disabled(!model.permissions.canAdminister || model.reportRetryBusy || (!selected && model.selectedReportIDs.count >= 32))
                }
                SettingsMemoryActionRow(
                    label: GoatL10n.sourceText("Retry selected reports"),
                    symbol: "arrow.clockwise",
                    disabled: model.selectedReportIDs.isEmpty || !model.permissions.canAdminister || model.reportRetryBusy
                ) {
                    Task { await model.retrySelectedReports() }
                }
            }
            if let notice = model.reportRetryNotice { SettingsMemoryInlineCopy(notice) }
            SettingsMemoryInlineCopy(GoatL10n.sourceText("History is live. Return to the first page to see new changes."))
            SettingsMemoryActionRow(label: GoatL10n.sourceText("Next history page"), symbol: "chevron.right", disabled: model.history?.nextCursor == nil) {
                Task { await model.nextHistoryPage() }
            }
            SettingsMemoryActionRow(label: GoatL10n.sourceText("First history page"), symbol: "chevron.left.2", disabled: model.historyCursor == nil) {
                Task { await model.firstHistoryPage() }
            }
        }
    }

    @ViewBuilder
    private func revertControls(
        item: GoatCoreLegacyMemoryItem,
        entry: GoatCoreLegacyMemoryHistoryResolution,
        history: GoatCoreLegacyMemoryHistoryPage
    ) -> some View {
        let display = SettingsMemoryLegacyPresentation.presentRevert(item: item, entry: entry, history: history)
        SettingsMemoryInlineCopy(display.windowLabel)
        if let timeNotice = display.timeNotice { SettingsMemoryInlineCopy(timeNotice) }
        if let reason = display.reason { SettingsMemoryInlineCopy(reason) }
        if let notice = display.notice { SettingsMemoryInlineCopy(notice) }
        if !model.permissions.canRevert { SettingsMemoryInlineCopy(GoatL10n.sourceText("Memory write permission is required to revert.")) }
        if let error = model.revertError { SettingsMemoryInlineCopy(error) }
        if let result = model.revertResult { SettingsMemoryInlineCopy(SettingsMemoryLegacyPresentation.revertResultLabel(result)) }
        if (model.revertResult == nil || model.revertResult?.status == "refused"), display.canRevert, model.permissions.canRevert {
            SettingsMemoryInlineCopy(GoatL10n.sourceText("Choose the retained original to restore."))
            ForEach(display.restorableRevisionIDs, id: \.self) { revID in
                let num = model.originalNumber(for: revID)
                let isSelected = model.selectedRevertResolutionID == entry.resolution.resolutionId && model.selectedRevertRevisionID == revID
                SettingsMemoryActionRow(label: isSelected ? GoatL10n.sourceText("Selected original \(num)") : GoatL10n.sourceText("Restore original \(num)"), disabled: model.revertBusy) {
                    model.selectRevertOriginal(resolutionID: entry.resolution.resolutionId, revisionID: revID)
                }
            }
            SettingsMemoryActionRow(
                label: model.revertError != nil ? GoatL10n.sourceText("Retry revert request") : GoatL10n.sourceText("Revert resolution"),
                disabled: model.selectedRevertResolutionID != entry.resolution.resolutionId || model.selectedRevertRevisionID == nil || model.revertBusy
            ) {
                Task { await model.submitRevert(for: entry) }
            }
            SettingsMemoryActionRow(label: GoatL10n.sourceText("Cancel revert"), disabled: model.revertBusy) {
                model.cancelRevert()
            }
        }
    }
}
