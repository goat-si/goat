import SwiftUI

/// Notes & Artifacts parity surface with searchable/tagged catalog, markdown draft editor & preview,
/// and `expected_version` optimistic concurrency conflict resolution.
public struct NotesScreen: View {
    @Environment(\.goatPalette) private var palette
    @State private var viewModel: NotesViewModel
    public let onBack: (() -> Void)?

    public init(
        client: any NotesClientProtocol,
        onBack: (() -> Void)? = nil
    ) {
        self._viewModel = State(initialValue: NotesViewModel(client: client))
        self.onBack = onBack
    }

    public init(
        viewModel: NotesViewModel,
        onBack: (() -> Void)? = nil
    ) {
        self._viewModel = State(initialValue: viewModel)
        self.onBack = onBack
    }

    public var body: some View {
        VStack(spacing: 0) {
            NotesHeaderBar(
                noteCount: viewModel.filteredNotes.count,
                onBack: onBack,
                onCreateNew: { viewModel.openNewNote() }
            )

            Divider().overlay(palette.border.color)

            filterHeader

            if let banner = viewModel.bannerMessage {
                statusBanner(banner)
            }

            catalogBody
        }
        .background(palette.screen.color)
        .sheet(
            isPresented: Binding(
                get: { viewModel.editorState != nil },
                set: { isPresented in
                    if !isPresented {
                        _ = viewModel.requestCloseEditor()
                    }
                }
            )
        ) {
            NoteEditorPaneView(viewModel: viewModel)
                .environment(\.goatPalette, palette)
                .interactiveDismissDisabled(viewModel.hasUnsavedDraftChanges)
        }
        .task {
            if case .idle = viewModel.loadState {
                await viewModel.load()
            }
        }
    }

    private var filterHeader: some View {
        VStack(alignment: .leading, spacing: 8) {
            GoatSearchField(
                "Search notes, markdown, or tags",
                text: Binding(
                    get: { viewModel.filter.query },
                    set: { viewModel.setQuery($0) }
                )
            )

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(NoteKindFilterOption.allCases) { option in
                        GoatFilterChip(
                            option.rawValue,
                            isSelected: viewModel.selectedKindOption == option
                        ) {
                            viewModel.selectedKindOption = option
                        }
                    }

                    GoatFilterChip(
                        "Pinned",
                        isSelected: viewModel.filter.pinnedOnly
                    ) {
                        viewModel.setPinnedOnly(!viewModel.filter.pinnedOnly)
                    }

                    ForEach(viewModel.allTags, id: \.self) { tag in
                        GoatFilterChip(
                            "#\(tag)",
                            isSelected: viewModel.filter.requiredTags.contains(tag)
                        ) {
                            viewModel.toggleTagFilter(tag)
                        }
                    }
                }
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 10)
        .background(palette.screen.color)
    }

    private func statusBanner(_ message: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "checkmark.circle")
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(palette.statusOnline.color)
            Text(message)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(2)
            Spacer()
            Button {
                viewModel.dismissBanner()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss notice")
        }
        .padding(.horizontal, 12)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 8)
    }

    @ViewBuilder
    private var catalogBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading notes", rowCount: 3)
        case .offline(let message):
            GoatErrorStateView(
                symbolName: "wifi.slash",
                title: "Notes offline",
                message: message,
                retryTitle: "Reconnect",
                onRetry: { Task { await viewModel.load() } }
            )
        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load notes",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .loaded:
            let notes = viewModel.filteredNotes
            if notes.isEmpty {
                if viewModel.hasActiveFilters {
                    GoatEmptyStateView(
                        symbolName: "line.3.horizontal.decrease.circle",
                        title: "No matching notes",
                        subtitle: "Adjust your search query, kind filter, or tag selection.",
                        actionTitle: "Clear filters",
                        onAction: { viewModel.clearFilters() }
                    )
                } else {
                    GoatEmptyStateView(
                        symbolName: "doc.text",
                        title: "No notes yet",
                        subtitle: "Create a markdown note or artifact to sync across devices.",
                        actionTitle: "New note",
                        onAction: { viewModel.openNewNote() }
                    )
                }
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                        ForEach(notes) { note in
                            NoteCatalogRowCard(note: note) {
                                viewModel.openNote(note)
                            }
                        }
                    }
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                }
                .refreshable {
                    await viewModel.load()
                }
            }
        }
    }
}
