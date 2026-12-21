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
    @State private var showDeleteConfirm = false
    @State private var showDiscardConfirm = false

    public init(
        viewModel: NoteDetailViewModel,
        onOpenConflict: (() -> Void)? = nil,
        onStartWork: (() -> Void)? = nil,
        onDeleted: (() -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.onOpenConflict = onOpenConflict
        self.onStartWork = onStartWork
        self.onDeleted = onDeleted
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
                    actionsBar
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
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(viewModel.title)
        .toolbar {
            if viewModel.canEdit {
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
                        .disabled(viewModel.isDeleting || viewModel.isSaving)
                    }
                }
                if viewModel.isEditing {
                    ToolbarItem(placement: .cancellationAction) {
                        Button(GoatL10n.string(.actionCancel, locale: effectiveLocale)) {
                            if viewModel.isDirty {
                                showDiscardConfirm = true
                            } else {
                                viewModel.discardEdits()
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
                viewModel.discardEdits()
            }
        } message: {
            Text(NotesL10n.unsavedNoteMessage(locale: effectiveLocale))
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
                    .disabled(!viewModel.canEdit || viewModel.isSaving || viewModel.isDeleting)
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
        TextEditor(text: $viewModel.body)
            .font(.system(size: 15, weight: .regular, design: .monospaced))
            .foregroundStyle(palette.foreground.color)
            .scrollContentBackground(.hidden)
            .frame(minHeight: 260)
            .padding(12)
            .background(
                RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                    .fill(palette.card.color)
            )
            .overlay(
                RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .accessibilityLabel(NotesL10n.markdownEditorLabel(locale: effectiveLocale))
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
                .disabled(viewModel.isDeleting || viewModel.isSaving)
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
        _viewModel = State(initialValue: NoteDetailViewModel(
            environmentID: environmentID,
            path: path,
            client: workspace.client
        ))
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
            onStartWork: workspace.navigator.canOpen(.noteStartWork) ? {
                workspace.navigator.navigate(.noteStartWork(GoatRouteParams([
                    "environmentId": environmentID,
                    "path": path,
                ])))
            } : nil,
            onDeleted: {
                workspace.navigator.goBack()
            }
        )
    }
}
