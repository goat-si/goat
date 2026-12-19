import SwiftUI

/// Fixed 52pt header for the Notes & Artifacts catalog surface.
public struct NotesHeaderBar: View {
    @Environment(\.goatPalette) private var palette
    public let noteCount: Int
    public let onBack: (() -> Void)?
    public let onCreateNew: () -> Void

    public init(
        noteCount: Int,
        onBack: (() -> Void)? = nil,
        onCreateNew: @escaping () -> Void
    ) {
        self.noteCount = noteCount
        self.onBack = onBack
        self.onCreateNew = onCreateNew
    }

    public var body: some View {
        HStack(spacing: 8) {
            if let onBack {
                Button(action: onBack) {
                    Image(systemName: "chevron.left")
                        .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Back")
            }

            HStack(spacing: 8) {
                Text("Notes")
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
                if noteCount > 0 {
                    Text("\(noteCount)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
            }

            Spacer(minLength: 8)

            Button(action: onCreateNew) {
                Image(systemName: "plus")
                    .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("New note")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
        .background(palette.screen.color)
    }
}

/// Flat neutral catalog card displaying note metadata, tags, pin state, and revision number.
public struct NoteCatalogRowCard: View {
    @Environment(\.goatPalette) private var palette
    public let note: NoteRecord
    public let onSelect: () -> Void

    public init(note: NoteRecord, onSelect: @escaping () -> Void) {
        self.note = note
        self.onSelect = onSelect
    }

    public var body: some View {
        Button(action: onSelect) {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    Image(systemName: note.kind.sfSymbol)
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                    Text(note.title)
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Spacer(minLength: 4)
                    if note.pinned {
                        Image(systemName: "pin.fill")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .accessibilityLabel("Pinned")
                    }
                    Text("v\(note.version)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }

                if !note.body.isEmpty {
                    Text(note.body)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                }

                HStack(spacing: 6) {
                    Text(note.kind.displayTitle)
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)

                    if !note.tags.isEmpty {
                        Text("·")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                        Text(note.tags.prefix(4).map { "#\($0)" }.joined(separator: " "))
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                    Spacer(minLength: 0)
                }
            }
            .padding(GoatTokens.Layout.cardPadding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("\(note.title), \(note.kind.displayTitle), version \(note.version)\(note.pinned ? ", pinned" : "")")
    }
}

/// Optimistic concurrency (`expected_version`) conflict banner with side-by-side Local vs Remote
/// summary and `Keep Local`, `Keep Remote`, and `Save as Copy` resolution actions.
public struct NoteConflictBannerView: View {
    @Environment(\.goatPalette) private var palette
    public let conflict: NoteConflict
    public let isResolving: Bool
    public let onResolve: (NoteConflictResolution) -> Void

    public init(
        conflict: NoteConflict,
        isResolving: Bool = false,
        onResolve: @escaping (NoteConflictResolution) -> Void
    ) {
        self.conflict = conflict
        self.isResolving = isResolving
        self.onResolve = onResolve
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: "exclamationmark.triangle.fill")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(palette.warning.color)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Revision conflict detected")
                        .font(GoatTokens.Typography.sectionTitle)
                        .foregroundStyle(palette.foreground.color)
                    Text("Your draft is based on v\(conflict.baseVersion), while remote is now v\(conflict.remoteVersion).")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
                Spacer(minLength: 0)
            }

            HStack(alignment: .top, spacing: 8) {
                comparisonColumn(
                    heading: "Local Draft (v\(conflict.baseVersion))",
                    title: conflict.localTitle,
                    body: conflict.localBody,
                    tags: conflict.localTags
                )
                comparisonColumn(
                    heading: "Remote (v\(conflict.remoteVersion))",
                    title: conflict.remoteTitle,
                    body: conflict.remoteBody,
                    tags: conflict.remoteTags
                )
            }

            HStack(spacing: 8) {
                GoatPrimaryButton(
                    NoteConflictResolution.keepLocal.displayTitle,
                    isDisabled: isResolving
                ) {
                    onResolve(.keepLocal)
                }
                GoatSecondaryButton(
                    NoteConflictResolution.keepRemote.displayTitle,
                    isDisabled: isResolving
                ) {
                    onResolve(.keepRemote)
                }
                GoatSecondaryButton(
                    NoteConflictResolution.saveAsCopy.displayTitle,
                    isDisabled: isResolving
                ) {
                    onResolve(.saveAsCopy)
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.warning.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private func comparisonColumn(
        heading: String,
        title: String,
        body: String,
        tags: [String]
    ) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(heading)
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()
            Text(title.isEmpty ? "(Untitled)" : title)
                .font(GoatTokens.Typography.pill)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
            Text(body.isEmpty ? "(Empty body)" : body)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(3)
            if !tags.isEmpty {
                Text(tags.map { "#\($0)" }.joined(separator: " "))
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
    }
}

/// Markdown editor draft pane/sheet with Write/Preview toggle, tag editor, conflict banner, and save/delete.
public struct NoteEditorPaneView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: NotesViewModel

    public init(viewModel: NotesViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        VStack(spacing: 0) {
            editorTopBar
            Divider().overlay(palette.border.color)

            if let state = viewModel.editorState {
                ScrollView {
                    VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                        if let conflict = viewModel.activeConflict,
                           conflict.noteId == state.draft.noteId
                        {
                            NoteConflictBannerView(
                                conflict: conflict,
                                isResolving: viewModel.isResolvingConflict
                            ) { strategy in
                                Task { _ = await viewModel.resolveConflict(strategy) }
                            }
                        }

                        if let error = state.validationError {
                            Text(error)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.danger.color)
                                .padding(.horizontal, 4)
                        }

                        modeAndKindControls(state: state)

                        if state.mode == .write {
                            writeEditorSection(state: state)
                                .disabled(
                                    viewModel.isDeletingNoteId == state.draft.noteId
                                    || viewModel.isResolvingConflictNoteId == state.draft.noteId
                                )
                        } else {
                            previewSection(state: state)
                        }
                    }
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                }
            }
        }
        .background(palette.screen.color)
        .confirmationDialog(
            "Delete \"\(viewModel.pendingDeleteConfirmation?.title ?? "note")\"?",
            isPresented: Binding(
                get: { viewModel.pendingDeleteConfirmation != nil },
                set: { isPresented in
                    if !isPresented {
                        viewModel.cancelDeleteConfirmation()
                    }
                }
            ),
            titleVisibility: .visible
        ) {
            Button("Delete Note", role: .destructive) {
                if let capturedTarget = viewModel.pendingDeleteConfirmation {
                    Task { _ = await viewModel.confirmDelete(target: capturedTarget) }
                }
            }
            Button("Cancel", role: .cancel) {
                viewModel.cancelDeleteConfirmation()
            }
        } message: {
            if let pending = viewModel.pendingDeleteConfirmation {
                Text("This permanently deletes \"\(pending.title)\" (v\(pending.version)) across synced devices.")
            }
        }
        .confirmationDialog(
            "Discard unsaved changes?",
            isPresented: Binding(
                get: { viewModel.isDiscardDraftPromptPresented },
                set: { isPresented in
                    if !isPresented {
                        viewModel.cancelDiscardDraftPrompt()
                    }
                }
            ),
            titleVisibility: .visible
        ) {
            Button("Save Draft") {
                viewModel.cancelDiscardDraftPrompt()
                Task {
                    if await viewModel.saveActiveDraft(), !viewModel.hasUnsavedDraftChanges {
                        viewModel.closeEditor()
                    }
                }
            }
            Button("Discard Changes", role: .destructive) {
                viewModel.confirmDiscardDraftAndClose()
            }
            Button("Keep Editing", role: .cancel) {
                viewModel.cancelDiscardDraftPrompt()
            }
        } message: {
            Text("You have uncommitted edits in this draft.")
        }
    }

    private var editorTopBar: some View {
        HStack(spacing: 8) {
            GoatSecondaryButton("Close") {
                _ = viewModel.requestCloseEditor()
            }

            Spacer()

            if let state = viewModel.editorState, !state.isNewNote {
                Text("v\(state.draft.baseVersion)\(state.draft.dirty ? " · Unsaved" : "")")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()

                GoatSecondaryButton("Delete", systemImage: "trash", isDestructive: true) {
                    viewModel.requestDeleteConfirmation(for: state.draft.noteId)
                }
                .accessibilityLabel("Delete \(state.draft.title.isEmpty ? "note" : state.draft.title)")
            }

            GoatPrimaryButton(
                viewModel.editorState?.isSaving == true ? "Saving..." : "Save",
                isDisabled: viewModel.editorState?.isSaving == true
                    || viewModel.isDeletingNoteId == viewModel.editorState?.draft.noteId
                    || viewModel.isResolvingConflictNoteId == viewModel.editorState?.draft.noteId
            ) {
                Task { _ = await viewModel.saveActiveDraft() }
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 8)
        .background(palette.screen.color)
    }

    private func modeAndKindControls(state: NotesEditorSheetState) -> some View {
        HStack(spacing: 8) {
            ForEach(NoteEditorMode.allCases) { mode in
                GoatFilterChip(mode.rawValue, isSelected: state.mode == mode) {
                    viewModel.setEditorMode(mode)
                }
            }
            Spacer()
            if state.isNewNote {
                ForEach(NoteItemKind.allCases) { kind in
                    GoatFilterChip(kind.displayTitle, isSelected: state.kind == kind) {
                        viewModel.setEditorKind(kind)
                    }
                }
            }
        }
    }

    private func writeEditorSection(state: NotesEditorSheetState) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            TextField(
                "Note title",
                text: Binding(
                    get: { viewModel.editorState?.draft.title ?? "" },
                    set: { viewModel.updateDraft(title: $0) }
                )
            )
            .font(GoatTokens.Typography.headerTitle)
            .foregroundStyle(palette.foreground.color)
            .textFieldStyle(.plain)
            .padding(12)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )

            tagEditorRow(state: state)

            VStack(alignment: .leading, spacing: 6) {
                Text("Markdown body")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)

                TextEditor(
                    text: Binding(
                        get: { viewModel.editorState?.draft.body ?? "" },
                        set: { viewModel.updateDraft(body: $0) }
                    )
                )
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(palette.foreground.color)
                .scrollContentBackground(.hidden)
                .padding(10)
                .frame(minHeight: 220)
                .background(palette.groupedCard.color)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
            }
        }
    }

    private func tagEditorRow(state: NotesEditorSheetState) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                TextField(
                    "Add tag (e.g. ios)",
                    text: Binding(
                        get: { viewModel.editorState?.tagInput ?? "" },
                        set: { viewModel.editorState?.tagInput = $0 }
                    )
                )
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .textFieldStyle(.plain)
                .padding(.horizontal, 12)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )

                GoatSecondaryButton("Add Tag") {
                    _ = viewModel.addDraftTag(viewModel.editorState?.tagInput ?? "")
                }
            }

            if !state.draft.tags.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(state.draft.tags, id: \.self) { tag in
                            Button {
                                viewModel.removeDraftTag(tag)
                            } label: {
                                HStack(spacing: 4) {
                                    Text("#\(tag)")
                                        .font(GoatTokens.Typography.badge)
                                    Image(systemName: "xmark")
                                        .font(.system(size: 10, weight: .semibold))
                                }
                                .foregroundStyle(palette.foreground.color)
                                .padding(.horizontal, 10)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .background(palette.groupedCard.color)
                                .clipShape(Capsule())
                                .overlay(
                                    Capsule()
                                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                                )
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("Remove tag \(tag)")
                        }
                    }
                }
            }
        }
    }

    private func previewSection(state: NotesEditorSheetState) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(state.draft.title.isEmpty ? "(Untitled)" : state.draft.title)
                .font(GoatTokens.Typography.headerTitle)
                .foregroundStyle(palette.foreground.color)

            if !state.draft.tags.isEmpty {
                HStack(spacing: 6) {
                    ForEach(state.draft.tags, id: \.self) { tag in
                        Text("#\(tag)")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3)
                            .background(palette.groupedCard.color)
                            .clipShape(Capsule())
                    }
                }
            }

            if state.draft.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Text("Nothing to preview yet.")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else {
                ThreadMarkdownRendererView(markdown: state.draft.body)
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }
}
