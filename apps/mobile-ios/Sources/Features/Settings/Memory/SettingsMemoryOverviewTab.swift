import SwiftUI

/// Overview tab of MemoryV2Screen (apps/mobile/src/features/settings/MemoryV2Screen.tsx:1000-1186).
struct SettingsMemoryOverviewTab: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsMemoryV2ViewModel
    @State private var showsNewPage = false
    @State private var pendingPage: SettingsMemoryNewPageSheet.Request?

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    var body: some View {
        scopeChipsSection
        searchSection
        fileListSections
        selectedFileSection
            .task(id: model.selectedFileKey) {
                await model.syncSelectedFileHistory()
            }
        effectivePromptSection
    }

    private var scopeChipsSection: some View {
        Section {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    filterChip(title: GoatL10n.string(.commonAll, locale: effectiveLocale), selected: model.scope == .all) { model.scope = .all }
                    filterChip(title: GoatL10n.string(.botsShared, locale: effectiveLocale), selected: model.scope == .shared) { model.scope = .shared }
                    ForEach(model.effectiveBots) { bot in
                        let value = SettingsMemoryV2Scope.bot(bot.botID)
                        filterChip(title: GoatL10n.sourceText("Bot: \(bot.name)"), selected: model.scope == value) { model.scope = value }
                    }
                }
                .padding(.vertical, 2)
            }
            .listRowBackground(palette.groupedCard.color)
        }
    }

    private var searchSection: some View {
        let searchLabel = GoatL10n.string(.memorySearchPlaceholder, locale: effectiveLocale)
        return Section(searchLabel) {
            VStack(alignment: .leading, spacing: 8) {
                TextField("\(searchLabel)...", text: $model.searchDraft)
                    .textFieldStyle(.roundedBorder)
                    .submitLabel(.search)
                    .onSubmit { Task { await model.submitSearch() } }
                    .accessibilityLabel(searchLabel)
                HStack(spacing: 8) {
                    filterChip(title: GoatL10n.string(.actionSearch, locale: effectiveLocale), selected: false) { Task { await model.submitSearch() } }
                    if !model.submittedQuery.isEmpty {
                        filterChip(title: GoatL10n.sourceText("Clear"), selected: false) { model.clearSearch() }
                    }
                }
            }
            .listRowBackground(palette.groupedCard.color)

            if !model.submittedQuery.isEmpty {
                if model.searchLoading {
                    Text(GoatL10n.sourceText("Searching memory..."))
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.groupedCard.color)
                } else if model.searchError {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(GoatL10n.sourceText("Could not search memory. Please try again."))
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                        filterChip(title: GoatL10n.sourceText("Try again"), selected: false) { Task { await model.submitSearch() } }
                    }
                    .listRowBackground(palette.groupedCard.color)
                } else {
                    if model.searchIncomplete {
                        Text(GoatL10n.sourceText("Search is incomplete. Some matches may be missing."))
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .listRowBackground(palette.groupedCard.color)
                    }
                    if model.searchHits.isEmpty {
                        Text(GoatL10n.sourceText("No matches found. That does not prove it was never saved."))
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .listRowBackground(palette.groupedCard.color)
                    } else {
                        ForEach(Array(model.searchHits.enumerated()), id: \.offset) { _, hit in
                            Button {
                                Task { await model.selectFile(path: hit.path) }
                            } label: {
                                HStack(alignment: .top, spacing: 12) {
                                    Image(systemName: "magnifyingglass")
                                        .foregroundStyle(palette.icon.color)
                                        .frame(width: 24)
                                        .accessibilityHidden(true)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(searchHitTitle(hit))
                                            .font(.body)
                                            .foregroundStyle(palette.foreground.color)
                                        if !hit.excerpt.isEmpty {
                                            Text(hit.excerpt)
                                                .font(.footnote)
                                                .foregroundStyle(palette.foregroundMuted.color)
                                        }
                                    }
                                }
                            }
                            .listRowBackground(palette.groupedCard.color)
                        }
                    }
                }
            }
        }
    }

    @ViewBuilder
    private var fileListSections: some View {
        if model.fileSections.isEmpty || model.canCreatePages {
            Section(GoatL10n.sourceText("Memory files")) {
                if model.fileSections.isEmpty {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(GoatL10n.sourceText("No memory files yet"))
                            .font(.body.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                        Text(GoatL10n.sourceText("Create USER.md or start a conversation to build memory."))
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
                if model.showsCreateUserFile {
                    Button { model.beginCreatingUserFile() } label: {
                        Label(SettingsMemoryNewPageL10n.createUserFile, systemImage: "person.text.rectangle")
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
                if model.canCreatePages {
                    Button { showsNewPage = true } label: {
                        Label(SettingsMemoryNewPageL10n.newPage, systemImage: "doc.badge.plus")
                    }
                    .listRowBackground(palette.groupedCard.color)
                    // The editor is a sheet too, so it opens once this one is gone.
                    .sheet(isPresented: $showsNewPage, onDismiss: openPendingPage) {
                        SettingsMemoryNewPageSheet(exists: model.hasFile) { pendingPage = $0 }
                    }
                }
            }
        }
        ForEach(model.groupedSections) { section in
            if section.group == .external {
                externalSourcesSection
            } else {
                Section(section.label) {
                    if section.group == .people && !model.entityKinds.isEmpty {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 8) {
                                ForEach(["all"] + model.entityKinds, id: \.self) { kind in
                                    let label = kind == "all" ? GoatL10n.sourceText("All") : SettingsMemoryV2Helpers.entityLabel(for: kind)
                                    filterChip(title: label, selected: model.activeEntityFilter == kind) {
                                        model.entityFilter = kind
                                    }
                                }
                            }
                        }
                        .listRowBackground(palette.groupedCard.color)
                    }
                    ForEach(section.files) { file in
                        Button {
                            Task { await model.selectFile(path: file.path) }
                        } label: {
                            HStack(spacing: 12) {
                                Image(systemName: file.group == .core ? "doc.text" : "folder")
                                    .foregroundStyle(palette.icon.color)
                                    .frame(width: 24)
                                    .accessibilityHidden(true)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(file.filingOnly ? GoatL10n.sourceText("\(file.path) (filing)") : file.path)
                                        .font(.body)
                                        .foregroundStyle(palette.foreground.color)
                                    Text("\(SettingsMemoryV2Helpers.formatBytes(file.bytes)) · \(file.synced ? GoatL10n.sourceText("Synced") : GoatL10n.sourceText("Local only"))")
                                        .font(.footnote)
                                        .monospacedDigit()
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                            }
                        }
                        .listRowBackground(file.path == model.selectedFile?.path ? palette.rowSelected.color : palette.groupedCard.color)
                    }
                }
            }
        }
    }

    private func openPendingPage() {
        guard let page = pendingPage else { return }
        pendingPage = nil
        model.beginCreatingPage(folder: page.folder, name: page.name)
    }

    private var externalSourcesSection: some View {
        Section {
            switch model.snapshot?.externalSources {
            case nil, .error:
                Text(GoatL10n.sourceText("External sources could not be loaded."))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.groupedCard.color)
            case .ready(let sources) where sources.isEmpty:
                Text(GoatL10n.sourceText("No external sources yet."))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.groupedCard.color)
            case .ready(let sources):
                ForEach(sources) { source in
                    HStack(alignment: .top, spacing: 12) {
                        Image(systemName: "folder")
                            .foregroundStyle(palette.icon.color)
                            .frame(width: 24)
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(source.label)
                                .font(.body)
                                .foregroundStyle(palette.foreground.color)
                            let stateText = SettingsMemoryV2Helpers.sourceStateLabel(for: source.state)
                            let dateText = SettingsMemoryV2Helpers.formatDateLabel(source.lastIndexedAt)
                            Text(GoatL10n.sourceText("\(stateText) · \(source.fileCount.formatted()) files · Last indexed \(dateText)"))
                                .font(.footnote)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
            }
        } header: {
            Text(GoatL10n.sourceText("External Sources"))
        } footer: {
            Text(GoatL10n.sourceText("Add or remove folders in Settings > Memory on a desktop."))
        }
    }

    @ViewBuilder
    private var selectedFileSection: some View {
        if let file = model.selectedFile {
            Section {
                VStack(alignment: .leading, spacing: 10) {
                    Text(GoatL10n.sourceText("Current facts"))
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(palette.foregroundMuted.color)
                    if let historyError = model.historyError {
                        Text(historyError)
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                        Button(GoatL10n.sourceText("Try again")) { Task { await model.loadSelectedFileHistory() } }
                            .buttonStyle(.settingsRowAction)
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                    } else if !file.currentFacts.isEmpty {
                        ForEach(Array(file.currentFacts.enumerated()), id: \.offset) { _, fact in
                            Text("- \(fact)")
                                .font(.footnote)
                                .foregroundStyle(palette.foreground.color)
                        }
                    } else if !file.contentLoaded {
                        HStack(spacing: 8) {
                            ProgressView()
                            Text(GoatL10n.sourceText("Loading file…"))
                                .font(.footnote)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    } else {
                        Text(GoatL10n.sourceText("No current facts recorded in this file."))
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }

                    if !file.historyEntries.isEmpty {
                        Text(GoatL10n.sourceText("History entries"))
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.top, 4)
                        ForEach(Array(file.historyEntries.enumerated()), id: \.offset) { _, entry in
                            Text("- \(entry)")
                                .font(.footnote)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                }
                .listRowBackground(palette.groupedCard.color)

                if model.canEdit(file) {
                    Button {
                        model.beginEditing(file)
                    } label: {
                        Label(SettingsL10n.pair(en: "Edit", ko: "편집", locale: effectiveLocale), systemImage: "pencil")
                    }
                    .listRowBackground(palette.groupedCard.color)
                }

                if model.confirmRemovePath == file.path {
                    Text(GoatL10n.sourceText("Remove this file from memory?"))
                        .font(.footnote)
                        .foregroundStyle(palette.foreground.color)
                        .listRowBackground(palette.groupedCard.color)
                    Button(role: .destructive) {
                        Task { await model.confirmRemove(path: file.path) }
                    } label: {
                        Label(model.removing ? GoatL10n.sourceText("Removing…") : GoatL10n.sourceText("Confirm remove"), systemImage: "trash")
                    }
                    .disabled(model.removing || model.undoBusy || model.undo?.queued == true || !model.online)
                    .listRowBackground(palette.groupedCard.color)
                    Button {
                        model.cancelRemove()
                    } label: {
                        Label(GoatL10n.sourceText("Cancel"), systemImage: "xmark")
                    }
                    .disabled(model.removing)
                    .listRowBackground(palette.groupedCard.color)
                } else {
                    Button {
                        model.requestRemove(path: file.path)
                    } label: {
                        Label(GoatL10n.sourceText("Remove"), systemImage: "trash")
                    }
                    .listRowBackground(palette.groupedCard.color)
                }

                Button(role: .destructive) {
                    model.forgetTarget = file
                } label: {
                    Label(GoatL10n.sourceText("Permanent Forget..."), systemImage: "exclamationmark.triangle")
                        .foregroundStyle(palette.danger.color)
                }
                .listRowBackground(palette.groupedCard.color)

                if let botID = file.botID, model.actions.onResetBotMemory != nil {
                    Button(role: .destructive) {
                        model.resetBotTarget = botID
                    } label: {
                        Label(GoatL10n.sourceText("Reset bot memory"), systemImage: "trash")
                            .foregroundStyle(palette.danger.color)
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
            } header: {
                Text(GoatL10n.sourceText("Selected file · \(file.path)"))
            } footer: {
                Text(GoatL10n.sourceText("Updated \(SettingsMemoryV2Helpers.formatDateLabel(file.updatedAt)) · \(SettingsMemoryV2Helpers.formatBytes(file.bytes))"))
            }
        }
    }

    private var effectivePromptSection: some View {
        Section {
            ForEach(model.effectiveSlots) { slot in
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text(slot.path ?? slot.slot)
                            .font(.body.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                        Spacer(minLength: 8)
                        Text(slot.included ? GoatL10n.sourceText("\(slot.charsUsed.formatted()) / \(slot.charsBudget.formatted()) chars") : GoatL10n.sourceText("Excluded"))
                            .font(.footnote)
                            .monospacedDigit()
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    if let reason = slot.reason, !reason.isEmpty {
                        Text(SettingsMemoryV2Helpers.promptReasonLabel(reason))
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    if slot.truncatedChars > 0 {
                        Text(GoatL10n.sourceText("This preview omits \(slot.truncatedChars.formatted()) characters."))
                            .font(.footnote)
                            .monospacedDigit()
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                .listRowBackground(palette.groupedCard.color)
            }
        } header: {
            Text(GoatL10n.sourceText("Effective Prompt"))
        } footer: {
            Text(GoatL10n.sourceText("Exact memory slots loaded at session start and their independent character budgets."))
        }
    }

    private func searchHitTitle(_ hit: SettingsMemoryV2SearchHit) -> String {
        guard let line = hit.line else { return hit.path }
        if let endLine = hit.endLine, endLine != line { return "\(hit.path):\(line)-\(endLine)" }
        return "\(hit.path):\(line)"
    }

    private func filterChip(title: String, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.footnote.weight(.medium))
                .foregroundStyle(selected ? palette.primaryForeground.color : palette.foreground.color)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .frame(minWidth: 44)
                .background(selected ? palette.primary.color : palette.groupedCard.color)
                .clipShape(Capsule())
                .overlay(Capsule().stroke(selected ? palette.primary.color : palette.border.color, lineWidth: 1))
        }
        .buttonStyle(.settingsRowAction)
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }
}
