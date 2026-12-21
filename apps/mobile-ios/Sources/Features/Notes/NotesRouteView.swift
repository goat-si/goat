import SwiftUI

/// Native SwiftUI port of RN `NotesRouteScreen` (`apps/mobile/src/features/notes/NotesRouteScreen.tsx`):
/// intro copy, hub selector chips, `folder/note.md` create form, danger notice banner, empty state card,
/// and grouped note list rows.
public struct NotesRouteView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: NotesRouteViewModel
    private let onOpenNote: ((String, NotesListRow) -> Void)?

    public init(
        viewModel: NotesRouteViewModel,
        onOpenNote: ((String, NotesListRow) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.onOpenNote = onOpenNote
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
                    ? "Notes sync with the selected hub. Offline edits queue until reconnected."
                    : "Select a hub to view and edit notes.")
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
                        title: "Connect a hub",
                        detail: "Pair with your hub to read and edit notes."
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
        .navigationTitle("Notes")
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
                    "This hub is offline."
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
                    .accessibilityLabel("New note path")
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
                        if let created = viewModel.createNote() {
                            onOpenNote?(hub.id, created)
                        }
                    } label: {
                        Text("Create note")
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
            } else {
                Text("This connection has read-only access.")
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
                Text("The hub returned a partial list.")
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
            }

            if viewModel.isLoading && viewModel.rows.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Connecting to the hub…")
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                    LibraryLoadingCard(label: "Connecting to the hub…")
                }
            } else if viewModel.rows.isEmpty {
                emptyCard(
                    title: "No notes yet.",
                    detail: hub.canEdit ? "Create a draft above." : "This hub has no notes to show."
                )
            } else {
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
                .accessibilityLabel("Dismiss notice")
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
                    if index == 0 || viewModel.rows[index - 1].groupLabel != row.groupLabel {
                        Text(row.groupLabel)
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
                            if let syncLabel = row.sync.label {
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
    private let workspace: WorkspaceViewModel
    @State private var viewModel: NotesRouteViewModel
    @State private var draftDetail: NotesListRow?

    public init(workspace: WorkspaceViewModel) {
        self.workspace = workspace
        _viewModel = State(initialValue: NotesRouteViewModel(hubs: Self.makeHubs(from: workspace.snapshot?.machines ?? [], client: workspace.client)))
    }

    public var body: some View {
        NotesRouteView(viewModel: viewModel) { hubID, row in
            if row.sync == .pending {
                let store = GoatNotesOutboxStore.forClient(workspace.client)
                let isRevoked = (try? workspace.client.isNotesEnvironmentRevoked(environmentID: hubID)) == true
                    || (try? store.isRevokedEnv(environmentID: hubID)) == true
                if isRevoked {
                    viewModel.inlineError = "This hub was revoked. Re-pair to create notes."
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
                    if let label = note.sync.label { Text(label) }
                }
                .navigationTitle(note.title)
                .toolbar { Button("Done") { draftDetail = nil } }
            }
        }
        .task(id: viewModel.selectedHubID) {
            await loadSelectedHubNotes()
        }
        .onAppear {
            if let hubID = viewModel.selectedHub?.id, !viewModel.isLoading {
                mergeOutboxRows(for: hubID, base: viewModel.rows.filter { $0.sync == .synced })
            }
        }
        .onChange(of: workspace.snapshot?.machines) { _, machines in
            viewModel.hubs = Self.makeHubs(from: machines ?? [], client: workspace.client)
            if viewModel.selectedHub == nil {
                draftDetail = nil
                if let first = viewModel.hubs.first { viewModel.selectHub(first.id) }
            }
        }
    }

    @MainActor
    private func loadSelectedHubNotes() async {
        guard let hub = viewModel.selectedHub else { return }
        guard hub.isConnected else {
            viewModel.isLoading = false
            viewModel.hostError = nil
            mergeOutboxRows(for: hub.id, base: [])
            return
        }
        viewModel.isLoading = true
        viewModel.hostError = nil
        defer { viewModel.isLoading = false }
        do {
            let feed = try await workspace.client.loadNotesFeed(environmentID: hub.id)
            viewModel.isTruncated = feed.truncated
            if let hubIndex = viewModel.hubs.firstIndex(where: { $0.id == hub.id }) {
                let existing = viewModel.hubs[hubIndex]
                if existing.canEdit != feed.canEdit {
                    viewModel.hubs[hubIndex] = NotesHubOption(
                        id: existing.id,
                        label: existing.label,
                        isConnected: existing.isConnected,
                        canEdit: feed.canEdit
                    )
                }
            }
            mergeOutboxRows(for: hub.id, base: feed.notes)
        } catch {
            viewModel.isTruncated = false
            viewModel.hostError = error.localizedDescription
            mergeOutboxRows(for: hub.id, base: [])
        }
    }

    @MainActor
    private func mergeOutboxRows(for hubID: String, base: [NotesListRow]) {
        var byPath: [String: NotesListRow] = Dictionary(uniqueKeysWithValues: base.map { ($0.path, $0) })
        let store = GoatNotesOutboxStore.forClient(workspace.client)
        for draft in store.entries(environmentID: hubID) {
            let sync: NotesListRow.SyncState = draft.isConflict ? .conflict : .pending
            let existing = byPath[draft.path]
            let parts = draft.path.split(separator: "/").map(String.init)
            let fileName = parts.last ?? draft.path
            let draftTitle = draft.title.flatMap { $0.isEmpty ? nil : $0 }
            let title = draftTitle ?? existing?.title ?? (fileName.hasSuffix(".md") ? String(fileName.dropLast(3)) : fileName)
            let folder = parts.count > 1 ? parts.dropLast().joined(separator: "/") : nil
            let preview = draft.body
                .split(whereSeparator: \.isNewline)
                .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                .first(where: { !$0.isEmpty })
                .map { String($0.prefix(120)) } ?? existing?.preview
            byPath[draft.path] = NotesListRow(
                path: draft.path,
                title: title,
                preview: preview,
                folder: folder,
                status: draft.status.label,
                pinned: existing?.pinned ?? false,
                sync: sync
            )
        }
        viewModel.rows = byPath.values.sorted { lhs, rhs in
            if lhs.pinned != rhs.pinned { return lhs.pinned }
            if lhs.groupLabel != rhs.groupLabel { return lhs.groupLabel < rhs.groupLabel }
            return lhs.path < rhs.path
        }
    }

    static func makeHubs(from machines: [MachineSummary], client: any GoatCoreClientProtocol) -> [NotesHubOption] {
        machines.map { machine in
            let connected = LibraryTabModel.isConnected(machine)
            let canEdit = client.canEditNotes(environmentID: machine.id)
            return NotesHubOption(
                id: machine.id,
                label: machine.name,
                isConnected: connected,
                canEdit: canEdit && (client is PreviewGoatCoreClient || connected)
            )
        }
    }
}
