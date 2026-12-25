import SwiftUI

/// Native SwiftUI port of RN `NotesRouteScreen` (`apps/mobile/src/features/notes/NotesRouteScreen.tsx`):
/// intro copy, hub selector chips, `folder/note.md` create form, danger notice banner, empty state card,
/// and grouped note list rows.
public struct NotesRouteView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var viewModel: NotesRouteViewModel
    private let onOpenNote: ((String, NotesListRow) -> Void)?

    public init(
        viewModel: NotesRouteViewModel,
        onOpenNote: ((String, NotesListRow) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.onOpenNote = onOpenNote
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

    private var createButtonFill: Color {
        isDark ? palette.groupedCard.color : GoatHexColor(hex: 0xECEEF2).color
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                Text(viewModel.selectedHub?.canEdit == true
                    ? NotesL10n.introEditable(locale: effectiveLocale)
                    : NotesL10n.introSelectHub(locale: effectiveLocale))
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)

                if !viewModel.hubs.isEmpty {
                    hubChipsRow
                }

                if let hub = viewModel.selectedHub {
                    environmentNotesBody(for: hub)
                } else {
                    emptyCard(
                        title: NotesL10n.connectHubTitle(locale: effectiveLocale),
                        detail: NotesL10n.connectHubDetail(locale: effectiveLocale)
                    )
                }
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
            .padding(.bottom, 24)
        }
        .scrollIndicators(.hidden)
        #if os(iOS)
        .scrollDismissesKeyboard(.interactively)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(NotesL10n.title(locale: effectiveLocale))
    }

    private var hubChipsRow: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(viewModel.hubs) { hub in
                    let isSelected = hub.id == viewModel.selectedHub?.id
                    Button {
                        viewModel.selectHub(hub.id)
                    } label: {
                        Text(hub.label)
                            .font(.system(size: 15, weight: .semibold))
                            .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foreground.color)
                            .padding(.horizontal, 18)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(
                                Capsule()
                                    .fill(isSelected ? palette.primary.color : palette.card.color)
                            )
                            .overlay(
                                Capsule()
                                    .strokeBorder(isSelected ? Color.clear : palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                            )
                    }
                    .buttonStyle(GoatPlainChromeButtonStyle())
                    .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : [.isButton])
                }
            }
        }
    }

    @ViewBuilder
    private func environmentNotesBody(for hub: NotesHubOption) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            if !hub.isConnected {
                neutralNotice(
                    NotesL10n.hubOfflineNotice(locale: effectiveLocale)
                )
            }

            if hub.canEdit {
                VStack(spacing: 8) {
                    TextField(
                        "folder/note.md",
                        text: $viewModel.newNotePath,
                        prompt: Text("folder/note.md").foregroundStyle(palette.iconMuted.color)
                    )
                    .font(.system(size: 16, weight: .regular))
                    .foregroundStyle(palette.foreground.color)
                    .textFieldStyle(.plain)
                    #if os(iOS)
                    .textInputAutocapitalization(.never)
                    #endif
                    .autocorrectionDisabled()
                    .tint(palette.focus.color)
                    .accessibilityLabel(NotesL10n.newNotePathAccessibilityLabel(locale: effectiveLocale))
                    .padding(.horizontal, 14)
                    .padding(.vertical, 12)
                    .frame(minHeight: 46)
                    .background(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .fill(palette.sheet.color)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )

                    Button {
                        if let created = viewModel.createNote(locale: effectiveLocale) {
                            onOpenNote?(hub.id, created)
                        }
                    } label: {
                        Text(NotesL10n.createNote(locale: effectiveLocale))
                            .font(.system(size: 15, weight: .medium))
                            .foregroundStyle(
                                viewModel.canCreateNote
                                    ? palette.foreground.color
                                    : palette.foregroundMuted.color
                            )
                            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .fill(createButtonFill)
                            )
                    }
                    .buttonStyle(GoatPlainChromeButtonStyle())
                    .disabled(!viewModel.canCreateNote)
                }
            } else if !viewModel.isLoading, let banner = viewModel.accessBanner(for: hub, locale: effectiveLocale) {
                Text(banner)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
            }

            if let inlineError = viewModel.inlineError {
                dangerNotice(inlineError) {
                    viewModel.inlineError = nil
                }
            }

            if let hostError = viewModel.hostError {
                dangerNotice(hostError, onDismiss: nil)
            }

            if viewModel.isTruncated {
                Text(NotesL10n.partialListNotice(locale: effectiveLocale))
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
            }

            switch viewModel.listState {
            case .loading:
                VStack(alignment: .leading, spacing: 8) {
                    Text(NotesL10n.connectingToHub(locale: effectiveLocale))
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                    LibraryLoadingCard(label: NotesL10n.connectingToHub(locale: effectiveLocale))
                }
            case .unknown:
                emptyCard(
                    title: GoatL10n.sourceText("Notes not loaded", locale: effectiveLocale),
                    detail: GoatL10n.sourceText("The notes of this hub appear once it answers.", locale: effectiveLocale)
                )
            case .none:
                emptyCard(
                    title: NotesL10n.emptyNotesTitle(locale: effectiveLocale),
                    detail: hub.canEdit
                        ? NotesL10n.emptyNotesDetailEditable(locale: effectiveLocale)
                        : NotesL10n.emptyNotesDetailReadOnly(locale: effectiveLocale)
                )
            case .notes:
                noteRowsList(hubID: hub.id)
            }
        }
    }

    private func dangerNotice(_ message: String, onDismiss: (() -> Void)?) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Text(message)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(palette.danger.color)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)

            if let onDismiss {
                Button(action: onDismiss) {
                    Image(systemName: "xmark")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.danger.color)
                        .frame(width: 28, height: 28)
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .accessibilityLabel(NotesL10n.dismissNotice(locale: effectiveLocale))
            }
        }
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

    private func neutralNotice(_ message: String) -> some View {
        Text(message)
            .font(.system(size: 14, weight: .regular))
            .foregroundStyle(palette.foregroundMuted.color)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(14)
            .background(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .fill(palette.card.color)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
    }

    private func emptyCard(title: String, detail: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title)
                .font(.system(size: 17, weight: .bold))
                .foregroundStyle(palette.foreground.color)
            Text(detail)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(18)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .fill(palette.sheet.color)
        )
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .accessibilityIdentifier("notes-empty-state")
    }

    private func noteRowsList(hubID: String) -> some View {
        LazyVStack(alignment: .leading, spacing: 14) {
            ForEach(Array(viewModel.rows.enumerated()), id: \.element.id) { index, row in
                VStack(alignment: .leading, spacing: 8) {
                    let currentGroup = row.localizedGroupLabel(locale: effectiveLocale)
                    if index == 0 || viewModel.rows[index - 1].localizedGroupLabel(locale: effectiveLocale) != currentGroup {
                        Text(currentGroup)
                            .font(.system(size: 17, weight: .bold))
                            .foregroundStyle(palette.foreground.color)
                    }
                    Button {
                        guard viewModel.selectedHub?.id == hubID else { return }
                        onOpenNote?(hubID, row)
                    } label: {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(row.title)
                                .font(.system(size: 16, weight: .bold))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                            if let preview = row.preview, !preview.isEmpty {
                                Text(preview)
                                    .font(GoatTokens.Typography.body)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .lineLimit(2)
                            }
                            Text("\(row.status) · \(row.path)")
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                            if let syncLabel = row.sync.localizedLabel(locale: effectiveLocale) {
                                HStack(spacing: 6) {
                                    Circle()
                                        .fill(row.sync == .conflict ? palette.warning.color : palette.foregroundMuted.color)
                                        .frame(width: 6, height: 6)
                                    Text(syncLabel)
                                        .font(.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                            }
                        }
                        .padding(16)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .fill(palette.card.color)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                    }
                    .buttonStyle(GoatPlainChromeButtonStyle())
                    .disabled(onOpenNote == nil)
                }
            }
        }
    }
}

/// Stateful route host for `.notes` that retains `NotesRouteViewModel` across parent redraws,
/// syncs hubs from `WorkspaceViewModel`, and loads live hub notes + session outbox drafts/conflicts.
public struct NotesRouteScreen: View {
    @Environment(\.locale) private var locale
    private let workspace: WorkspaceViewModel
    @State private var viewModel: NotesRouteViewModel
    @State private var draftDetail: NotesListRow?
    @State private var hasAppeared = false

    public init(workspace: WorkspaceViewModel) {
        self.workspace = workspace
        _viewModel = State(initialValue: NotesRouteViewModel(hubs: Self.makeHubs(from: workspace.snapshot?.machines ?? [], client: workspace.client)))
    }

    private struct SelectedHubLoadKey: Equatable {
        let id: String?
        let isConnected: Bool?
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    /// The computer answered that it has no Notes service.
    private var isUnavailable: Bool {
        viewModel.selectedHub?.accessState == .hostUnsupported && !workspace.client.offersNotes
    }

    public var body: some View {
        if isUnavailable { NotesUnavailableView() } else { page }
    }

    private var page: some View {
        NotesRouteView(viewModel: viewModel) { hubID, row in
            if row.sync == .pending {
                let store = GoatNotesOutboxStore.forClient(workspace.client)
                let isRevoked = (try? workspace.client.isNotesEnvironmentRevoked(environmentID: hubID)) == true
                    || (try? store.isRevokedEnv(environmentID: hubID)) == true
                if isRevoked {
                    viewModel.inlineError = NotesL10n.revokedCreateError(locale: effectiveLocale)
                    viewModel.rows.removeAll { $0.path == row.path && $0.sync == .pending }
                    return
                }
                if store.entry(environmentID: hubID, path: row.path) == nil {
                    _ = try? store.enqueue(
                        environmentID: hubID,
                        path: row.path,
                        title: row.title,
                        body: "",
                        status: .idea,
                        baseRevision: nil
                    )
                }
            }
            if workspace.navigator.canOpen(.note),
               workspace.navigator.navigate(.note(environmentId: hubID, path: row.path)) { return }
            draftDetail = row
        }
        .sheet(item: $draftDetail) { note in
            NavigationStack {
                List {
                    Text(note.path)
                    if let preview = note.preview { Text(preview) }
                    if let label = note.sync.localizedLabel(locale: effectiveLocale) { Text(label) }
                }
                .navigationTitle(note.title)
                .toolbar { Button(GoatL10n.string(.actionDone, locale: effectiveLocale)) { draftDetail = nil } }
            }
        }
        .task(id: SelectedHubLoadKey(id: viewModel.selectedHubID, isConnected: viewModel.selectedHub?.isConnected)) {
            await loadSelectedHubNotes()
        }
        .notesOutboxWorker(workspace: workspace) { await loadSelectedHubNotes() }
        .onAppear {
            // S1-P0-6: When returning from NoteDetailView (after creating or deleting a note),
            // reload from the hub instead of merging stale `.synced` rows so created notes never
            // vanish and deleted notes never linger as zombies.
            if hasAppeared {
                if !viewModel.isLoading {
                    Task { await loadSelectedHubNotes() }
                }
            } else {
                hasAppeared = true
            }
        }
        .onChange(of: workspace.snapshot?.machines) { _, machines in
            let previousByID = Dictionary(uniqueKeysWithValues: viewModel.hubs.map { ($0.id, $0) })
            viewModel.hubs = Self.makeHubs(from: machines ?? [], client: workspace.client).map { hub in
                guard hub.isConnected,
                      hub.accessState == .checking,
                      let prior = previousByID[hub.id],
                      prior.isConnected,
                      prior.accessState != .checking else {
                    return hub
                }
                return NotesHubOption(
                    id: hub.id,
                    label: hub.label,
                    isConnected: hub.isConnected,
                    canEdit: prior.canEdit,
                    accessState: prior.accessState
                )
            }
            if viewModel.selectedHub == nil {
                draftDetail = nil
                if let first = viewModel.hubs.first { viewModel.selectHub(first.id) }
            }
        }
    }

    @MainActor
    private func loadSelectedHubNotes() async {
        await viewModel.loadSelectedHubNotes(client: workspace.client)
    }

    static func makeHubs(from machines: [MachineSummary], client: any GoatCoreClientProtocol) -> [NotesHubOption] {
        machines.map { machine in
            let connected = LibraryTabModel.isConnected(machine)
            let isPreview = client is PreviewGoatCoreClient
            let clientCanEdit = client.canEditNotes(environmentID: machine.id)
            let canEdit = clientCanEdit && (isPreview || connected)
            let accessState: NotesHubAccessState
            if canEdit {
                accessState = .editable
            } else if !connected && !isPreview {
                accessState = .offline
            } else {
                let raw = client.notesAccessState(environmentID: machine.id)
                accessState = raw == .editable ? .connectionReadOnly : raw
            }
            return NotesHubOption(
                id: machine.id,
                label: machine.name,
                isConnected: connected,
                canEdit: canEdit,
                accessState: accessState
            )
        }
    }
}
