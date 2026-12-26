import SwiftUI

/// Native SwiftUI port of RN `NoteRouteScreen` (`apps/mobile/src/features/notes/NoteRouteScreen.tsx`):
/// reader/editor surface with status picker (`Idea` / `Doing` / `Done`), conflict banner,
/// `Start work` entry point, and destructive delete confirmation.
public struct NoteDetailView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var viewModel: NoteDetailViewModel
    private let onOpenConflict: (() -> Void)?
    private let onStartWork: (() -> Void)?
    private let onDeleted: (() -> Void)?
    private let onDraftDiscarded: (() -> Void)?
    private let workspace: WorkspaceViewModel?
    @State private var showDeleteConfirm = false
    @State private var showDiscardConfirm = false
    @State private var draftToDiscard: GoatNoteOutboxEntry?
    @State private var undoHistory: NoteUndoHistory
    @State private var editorSelection: TextSelection?
    @State private var isPreviewingMarkdown = false
    @State private var showLinkSheet = false
    @State private var linkSheetInitialTitle = ""
    @State private var pendingLinkRange: NSRange?

    public init(
        viewModel: NoteDetailViewModel,
        onOpenConflict: (() -> Void)? = nil,
        onStartWork: (() -> Void)? = nil,
        onDeleted: (() -> Void)? = nil,
        onDraftDiscarded: (() -> Void)? = nil,
        workspace: WorkspaceViewModel? = nil
    ) {
        self.viewModel = viewModel
        self.onOpenConflict = onOpenConflict
        self.onStartWork = onStartWork
        self.onDeleted = onDeleted
        self.onDraftDiscarded = onDraftDiscarded
        self.workspace = workspace
        self._undoHistory = State(initialValue: NoteUndoHistory(initialText: viewModel.body))
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var isDark: Bool {
        RNWorkspaceSurfaces.isDark(palette)
    }

    private var dangerSurface: Color {
        isDark ? GoatHexColor(hex: 0x3A1E22).color : GoatHexColor(hex: 0xFBECEF).color
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                headerMetaBar

                if viewModel.hasConflict {
                    conflictBanner
                }

                if let error = viewModel.errorMessage, !error.isEmpty {
                    dangerBanner(error)
                }

                if viewModel.isLoading && !viewModel.hasLoaded {
                    LibraryLoadingCard(label: NotesL10n.loadingNote(locale: effectiveLocale))
                } else if viewModel.isEditing {
                    editorCard
                } else {
                    readerCard
                }

                if !viewModel.isEditing {
                    syncBar
                    actionsBar
                    if !viewModel.threads.isEmpty {
                        NoteLinkedThreadsView(links: viewModel.threads, environmentID: viewModel.environmentID, workspace: workspace)
                    }
                }
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
            .padding(.bottom, 28)
        }
        .scrollIndicators(.hidden)
        #if os(iOS)
        .scrollDismissesKeyboard(.interactively)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        // The way out of an open edit is Save or Cancel, which asks first.
        .noteLeaveGuard(isBlocked: viewModel.shouldPreventLeave)
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(viewModel.title)
        .toolbar {
            // An open editor keeps Save and Cancel even when the hub stops accepting edits: Save then stores on the phone.
            if viewModel.canEdit || viewModel.isEditing {
                ToolbarItem(placement: .primaryAction) {
                    if viewModel.isEditing {
                        Button(viewModel.isSaving
                            ? NotesL10n.saving(locale: effectiveLocale)
                            : GoatL10n.string(.actionSave, locale: effectiveLocale)) {
                            Task { _ = await viewModel.save() }
                        }
                        .disabled(viewModel.isSaving)
                    } else {
                        Button(GoatL10n.string(.actionEdit, locale: effectiveLocale)) {
                            viewModel.isEditing = true
                        }
                        .disabled(viewModel.isDeleting || viewModel.isSaving || !viewModel.isBodyAvailable)
                    }
                }
                if viewModel.isEditing {
                    ToolbarItem(placement: .cancellationAction) {
                        Button(GoatL10n.string(.actionCancel, locale: effectiveLocale)) {
                            if viewModel.isDirty {
                                showDiscardConfirm = true
                            } else {
                                viewModel.cancelEditing()
                            }
                        }
                        .disabled(viewModel.isSaving)
                    }
                }
            }
        }
        .alert(NotesL10n.unsavedNoteTitle(locale: effectiveLocale), isPresented: $showDiscardConfirm) {
            Button(NotesL10n.keepEditing(locale: effectiveLocale), role: .cancel) {}
            Button(NotesL10n.discardEdits(locale: effectiveLocale), role: .destructive) {
                viewModel.cancelEditing()
                undoHistory.reset(to: viewModel.body)
                isPreviewingMarkdown = false
                // Typing from an earlier visit started from an older copy of the note.
                Task { await viewModel.load() }
            }
        } message: {
            Text(NotesL10n.unsavedNoteMessage(locale: effectiveLocale))
        }
        .alert(
            NotesL10n.discardSavedEditsTitle(locale: effectiveLocale),
            isPresented: Binding(get: { draftToDiscard != nil }, set: { if !$0 { draftToDiscard = nil } }),
            presenting: draftToDiscard
        ) { draft in
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {}
            Button(NotesL10n.discardConfirm(locale: effectiveLocale), role: .destructive) {
                guard viewModel.discardEdits(expectedUpdatedAtMs: draft.localUpdatedAtMs) else { return }
                if let onDraftDiscarded {
                    onDraftDiscarded()
                } else {
                    Task { await viewModel.load() }
                }
            }
        } message: { _ in
            Text(NotesL10n.discardSavedEditsMessage(locale: effectiveLocale))
        }
        .sheet(isPresented: $showLinkSheet, onDismiss: { pendingLinkRange = nil }) {
            NoteLinkInsertSheet(initialTitle: linkSheetInitialTitle) { title, url in
                let captured = pendingLinkRange.map {
                    NoteMarkdownFormatter.safeUTF16Range($0, in: viewModel.body)
                }
                applyFormatting(.link, overrideSelection: captured, linkTitle: title, linkURL: url)
                pendingLinkRange = nil
            }
        }
        .onChange(of: viewModel.body) { _, newValue in
            guard newValue != undoHistory.currentText else { return }
            if viewModel.isEditing {
                undoHistory.record(newValue)
            } else {
                undoHistory.reset(to: newValue)
            }
        }
        .onChange(of: viewModel.isEditing) { _, editing in
            if editing {
                if !viewModel.isDirty {
                    undoHistory.reset(to: viewModel.body)
                }
                isPreviewingMarkdown = false
            } else {
                isPreviewingMarkdown = false
            }
        }
        .alert(NotesL10n.deleteNoteConfirmTitle(locale: effectiveLocale), isPresented: $showDeleteConfirm) {
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {}
            Button(GoatL10n.string(.actionDelete, locale: effectiveLocale), role: .destructive) {
                Task {
                    if await viewModel.delete() {
                        onDeleted?()
                    }
                }
            }
        } message: {
            Text(NotesL10n.deleteNoteConfirmMessage(path: viewModel.path, locale: effectiveLocale))
        }
        .task {
            await viewModel.load()
            if !viewModel.isEditing || !viewModel.isDirty {
                undoHistory.reset(to: viewModel.body)
            }
        }
        .onAppear {
            if viewModel.hasLoaded && !viewModel.isEditing && !viewModel.isSaving && !viewModel.isDeleting {
                Task { await viewModel.load() }
            }
        }
    }

    private var headerMetaBar: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(viewModel.path)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)

            HStack(spacing: 8) {
                ForEach(GoatNoteStatus.allCases, id: \.self) { option in
                    let selected = viewModel.status == option
                    Button {
                        guard viewModel.canEdit else { return }
                        viewModel.status = option
                        if !viewModel.isEditing {
                            Task { _ = await viewModel.save() }
                        }
                    } label: {
                        Text(option.localizedLabel(locale: effectiveLocale))
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(selected ? palette.primaryForeground.color : palette.foreground.color)
                            .padding(.horizontal, 14)
                            .frame(minHeight: 34)
                            .background(
                                Capsule()
                                    .fill(selected ? palette.primary.color : palette.card.color)
                            )
                            .overlay(
                                Capsule()
                                    .strokeBorder(selected ? Color.clear : palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                            )
                    }
                    .buttonStyle(GoatPlainChromeButtonStyle())
                    .disabled(!viewModel.canEdit || viewModel.isSaving || viewModel.isDeleting || !viewModel.isBodyAvailable)
                }
            }
        }
    }

    /// Saved-draft state, "Refresh / sync" and "Discard saved edits" (RN `NoteRouteScreen.tsx:421-478`).
    private var syncBar: some View {
        VStack(alignment: .leading, spacing: 8) {
            if viewModel.savedDraft != nil, !viewModel.hasConflict {
                Text(viewModel.isSyncing || viewModel.isSaving
                    ? NotesL10n.syncing(locale: effectiveLocale)
                    : NotesL10n.draftWaitingToSync(locale: effectiveLocale))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            HStack(spacing: 10) {
                NoteSecondaryButton(title: NotesL10n.refreshAndSync(locale: effectiveLocale)) {
                    Task { await viewModel.refreshAndSync() }
                }
                .disabled(!viewModel.canRefresh)
                if let draft = viewModel.savedDraft {
                    NoteSecondaryButton(title: NotesL10n.discardSavedEdits(locale: effectiveLocale)) {
                        draftToDiscard = draft
                    }
                    .disabled(viewModel.isSaving || viewModel.isDeleting || viewModel.isSyncing)
                }
            }
        }
    }

    private var conflictBanner: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                Text(NotesL10n.syncConflict(locale: effectiveLocale))
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
                Text(NotesL10n.conflictBannerDetail(locale: effectiveLocale))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            if let onOpenConflict {
                Button(NotesL10n.compareVersions(locale: effectiveLocale), action: onOpenConflict)
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(palette.primaryForeground.color)
                    .padding(.horizontal, 12)
                    .frame(minHeight: 36)
                    .background(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .fill(palette.primary.color)
                    )
                    .buttonStyle(GoatPlainChromeButtonStyle())
            }
        }
        .padding(14)
        .background(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .fill(palette.card.color)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(palette.warning.color.opacity(0.45), lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private var readerCard: some View {
        VStack(alignment: .leading, spacing: 8) {
            if viewModel.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Text(NotesL10n.emptyNote(locale: effectiveLocale))
                    .goatFont(.body)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else {
                ThreadMarkdownRendererView(
                    markdown: viewModel.body,
                    isMutedProse: false,
                    insideBorderedSurface: true
                )
                .noteFileLinks(viewModel)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .fill(palette.card.color)
        )
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private var editorCard: some View {
        VStack(alignment: .leading, spacing: 0) {
            NoteWysiwygToolbar(
                isDisabled: viewModel.isSaving || viewModel.isDeleting || !viewModel.canEdit,
                canUndo: undoHistory.canUndo,
                canRedo: undoHistory.canRedo,
                isPreviewing: isPreviewingMarkdown,
                onFormat: { action in
                    if action == .link {
                        let safe = NoteMarkdownFormatter.safeRange(currentSelectionRange(), in: viewModel.body)
                        linkSheetInitialTitle = String(viewModel.body[safe])
                        pendingLinkRange = NSRange(safe, in: viewModel.body)
                        showLinkSheet = true
                    } else {
                        applyFormatting(action)
                    }
                },
                onUndo: performUndo,
                onRedo: performRedo,
                onTogglePreview: { isPreviewingMarkdown.toggle() }
            )

            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)

            if isPreviewingMarkdown {
                Group {
                    if viewModel.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        Text(NotesL10n.emptyNote(locale: effectiveLocale))
                            .goatFont(.body)
                            .foregroundStyle(palette.foregroundMuted.color)
                    } else {
                        ThreadMarkdownRendererView(
                            markdown: viewModel.body,
                            isMutedProse: false,
                            insideBorderedSurface: true
                        )
                        .noteFileLinks(viewModel)
                    }
                }
                .frame(maxWidth: .infinity, minHeight: 260, alignment: .topLeading)
                .padding(14)
            } else {
                TextEditor(text: $viewModel.body, selection: $editorSelection)
                    .font(.system(size: 15, weight: .regular, design: .monospaced))
                    .foregroundStyle(palette.foreground.color)
                    .scrollContentBackground(.hidden)
                    .frame(minHeight: 260)
                    .padding(12)
                    .accessibilityLabel(NotesL10n.markdownEditorLabel(locale: effectiveLocale))
            }
        }
        .background(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .fill(palette.card.color)
        )
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private func currentSelectionRange() -> Range<String.Index>? {
        guard let selection = editorSelection else { return nil }
        switch selection.indices {
        case .selection(let range):
            return range
        case .multiSelection(let rangeSet):
            return rangeSet.ranges.first
        @unknown default:
            return nil
        }
    }

    private func applyFormatting(
        _ action: NoteMarkdownFormatAction,
        overrideSelection: Range<String.Index>? = nil,
        linkTitle: String? = nil,
        linkURL: String? = nil
    ) {
        let selection = overrideSelection ?? currentSelectionRange()
        let result = NoteMarkdownFormatter.apply(
            action,
            to: viewModel.body,
            selection: selection,
            linkTitle: linkTitle,
            linkURL: linkURL
        )
        guard result.text != viewModel.body else { return }
        undoHistory.record(result.text)
        viewModel.body = result.text
        editorSelection = TextSelection(range: result.selectionRange)
    }

    private func performUndo() {
        guard let previous = undoHistory.undo() else { return }
        viewModel.body = previous
        editorSelection = TextSelection(insertionPoint: previous.endIndex)
    }

    private func performRedo() {
        guard let next = undoHistory.redo() else { return }
        viewModel.body = next
        editorSelection = TextSelection(insertionPoint: next.endIndex)
    }

    private var actionsBar: some View {
        VStack(spacing: 10) {
            if let onStartWork {
                Button(action: onStartWork) {
                    Text(NotesL10n.startWork(locale: effectiveLocale))
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(palette.primaryForeground.color)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .fill(palette.primary.color)
                        )
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
            }

            if viewModel.canEdit {
                Button {
                    showDeleteConfirm = true
                } label: {
                    Text(viewModel.isDeleting
                        ? NotesL10n.deleting(locale: effectiveLocale)
                        : NotesL10n.deleteNote(locale: effectiveLocale))
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(palette.danger.color)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .fill(dangerSurface)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(palette.danger.color.opacity(0.3), lineWidth: GoatTokens.Layout.borderWidth)
                        )
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .disabled(viewModel.isDeleting || viewModel.isSaving || viewModel.savedDraft != nil)
                .opacity(viewModel.savedDraft == nil ? 1 : 0.45)
            }
        }
    }

    private func dangerBanner(_ message: String) -> some View {
        Text(message)
            .font(.system(size: 14, weight: .medium))
            .foregroundStyle(palette.danger.color)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(14)
            .background(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .fill(dangerSurface)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .strokeBorder(palette.danger.color.opacity(0.35), lineWidth: GoatTokens.Layout.borderWidth)
            )
    }
}

/// Stateful route host for `.note(environmentId:path:)`.
public struct NoteDetailRouteScreen: View {
    private let workspace: WorkspaceViewModel
    private let environmentID: String
    private let path: String
    @State private var viewModel: NoteDetailViewModel

    public init(environmentID: String, path: String, workspace: WorkspaceViewModel) {
        self.workspace = workspace
        self.environmentID = environmentID
        self.path = path
        _viewModel = State(initialValue: Self.makeViewModel(environmentID: environmentID, path: path, workspace: workspace))
    }

    static func makeViewModel(environmentID: String, path: String, workspace: WorkspaceViewModel) -> NoteDetailViewModel {
        NoteDetailViewModel(environmentID: environmentID, path: path, client: workspace.client, typing: .shared)
    }

    /// Whatever takes the note off the screen stores its unsaved text first.
    static func storeBeforeLeaving(_ note: NoteDetailViewModel, navigator: GoatNavigator) {
        navigator.askBeforeLeaving(.note(environmentId: note.environmentID, path: note.path), owner: note) { [weak note] in
            note?.storeTypingBeforeLeaving() ?? true
        }
    }

    public var body: some View {
        NoteDetailView(
            viewModel: viewModel,
            onOpenConflict: workspace.navigator.canOpen(.noteConflict) ? {
                workspace.navigator.navigate(.noteConflict(GoatRouteParams([
                    "environmentId": environmentID,
                    "path": path,
                ])))
            } : nil,
            onStartWork: workspace.navigator.canOpen(.noteStartWork) && workspace.client.offersNotes(environmentID: environmentID) ? {
                workspace.navigator.navigate(.noteStartWork(GoatRouteParams([
                    "environmentId": environmentID,
                    "path": path,
                ])))
            } : nil,
            onDeleted: {
                workspace.navigator.goBack()
            },
            onDraftDiscarded: {
                workspace.navigator.goBack()
            },
            workspace: workspace
        )
        .notesOutboxWorker(workspace: workspace)
        .onAppear { Self.storeBeforeLeaving(viewModel, navigator: workspace.navigator) }
    }
}
