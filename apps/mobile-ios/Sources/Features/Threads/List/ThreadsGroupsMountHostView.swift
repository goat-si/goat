import SwiftUI

/// Thread groups above the thread list, and above the empty state. With no groups there is nothing to draw (RN
/// `MobileThreadGroupsSection`, Web `ThreadGroupSections`), and the first one is made from a thread's menu. Search hides them.
struct ThreadsGroupsMountHostView: View {
    let viewModel: ThreadsViewModel
    let workspace: WorkspaceViewModel
    let threads: [ThreadSummary]
    let onOpenThread: (ThreadSummary) -> Void
    @Environment(\.workspaceTabActive) private var isTabActive

    var body: some View {
        let store = viewModel.threadGroups
        let searching = viewModel.isSearchPresented && !viewModel.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        // A hidden tab keeps its frozen list.
        let sections = searching ? [] : viewModel.resolvedThreadGroupSections(
            threads: store.namedThreads(workspace: isTabActive ? workspace.threads : [], listed: threads), listed: threads
        )
        if !sections.isEmpty {
            ThreadGroupsSectionListView(
                sections: sections,
                onSelectThread: onOpenThread,
                onRenameGroup: { store.promptToRename($0) },
                onDeleteGroup: { store.groupPrompt = .delete($0) },
                onOpenBoard: { store.boardGroup = $0 },
                onMoveGroup: { group, direction in
                    Task { await store.moveGroup(group, direction, in: sections.map(\.group), client: workspace.client) }
                }
            )
        }
    }
}

/// Keeps the group subscriptions running and presents the group prompts, the parent picker and Arrange
/// threads. It wraps the whole tab: a list row with nothing to show would never start them.
struct ThreadsOrganizeMount: ViewModifier {
    let viewModel: ThreadsViewModel
    let workspace: WorkspaceViewModel
    let threads: [ThreadSummary]
    let refresh: @MainActor () async -> Void
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    private var onlineMachineIDs: [String] {
        workspace.machines.filter { $0.status.countsAsOnline }.map(\.id).sorted()
    }

    private func sync() {
        viewModel.syncThreadGroups(client: workspace.client, connectedMachineIDs: onlineMachineIDs)
    }

    func body(content: Content) -> some View {
        @Bindable var store = viewModel.threadGroups
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        content
            .task(id: onlineMachineIDs) { sync() }
            .onReceive(
                NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange).receive(on: DispatchQueue.main)
            ) { _ in
                // A machine can read as online just before its socket is attached, and a reconnect swaps the socket.
                sync()
            }
            .modifier(ThreadGroupPrompts(store: store, workspace: workspace, language: language))
            .sheet(item: $store.parentPickerThread) { source in
                ThreadParentPickerSheet(
                    source: source, threads: workspace.threads + threads,
                    onClose: { store.parentPickerThread = nil },
                    onPick: { parent in
                        store.parentPickerThread = nil
                        Task { await viewModel.setThreadParent(source, to: parent, client: workspace.client, refresh: refresh) }
                    }
                )
                .environment(\.goatPalette, palette)
            }
            .sheet(item: $store.projectMoveThread) { thread in
                ThreadProjectMoveSheet(
                    thread: thread, client: workspace.client, onClose: { store.projectMoveThread = nil }, onMoved: refresh
                )
                .environment(\.goatPalette, palette)
            }
            .sheet(item: $store.boardGroup) { group in
                ThreadGroupBoardSheet(viewModel: viewModel, workspace: workspace, group: group, threads: threads, refresh: refresh,
                                      onClose: { store.boardGroup = nil })
                    .environment(\.goatPalette, palette)
            }
            .sheet(isPresented: $store.isArrangePresented) {
                ArrangeThreadsSheetView(viewModel: viewModel, workspace: workspace, refresh: refresh,
                                        onClose: { store.isArrangePresented = false })
                    .environment(\.goatPalette, palette)
            }
    }
}

/// New group, rename, delete and failure prompts.
private struct ThreadGroupPrompts: ViewModifier {
    @Bindable var store: ThreadGroupsStore
    let workspace: WorkspaceViewModel
    let language: Locale

    private var hasTitle: Bool { !store.groupTitleDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    private func text(_ english: GoatL10nSourceText, _ korean: String) -> String { ThreadOrganizeCopy.text(english, korean, language) }

    private func presented(_ matches: @escaping (ThreadGroupPrompt) -> Bool) -> Binding<Bool> {
        Binding(get: { store.groupPrompt.map(matches) ?? false }, set: { if !$0 { store.groupPrompt = nil } })
    }

    func body(content: Content) -> some View {
        content
            .alert(text("New thread group", "새 스레드 그룹"), isPresented: presented { if case .create = $0 { true } else { false } },
                   presenting: store.groupPrompt) { prompt in
                TextField(text("Group title", "그룹 이름"), text: $store.groupTitleDraft)
                Button(text("Create", "만들기")) {
                    guard case .create(let environmentID, let thread) = prompt else { return }
                    let title = store.groupTitleDraft
                    Task { await store.createGroup(title: title, with: thread, environmentID: environmentID, client: workspace.client) }
                }
                .disabled(!hasTitle)
                Button(GoatL10n.string(.actionCancel, locale: language), role: .cancel) {}
            } message: { prompt in
                if case .create(_, let thread) = prompt {
                    Text(text("Starts with “\(GoatThreadTitle.display(thread.title))”.", "“\(GoatThreadTitle.display(thread.title))” 스레드로 시작합니다."))
                }
            }
            .alert(text("Rename thread group", "스레드 그룹 이름 변경"),
                   isPresented: presented { if case .rename = $0 { true } else { false } }, presenting: store.groupPrompt) { prompt in
                TextField(text("Group title", "그룹 이름"), text: $store.groupTitleDraft)
                Button(text("Save", "저장")) {
                    guard case .rename(let group) = prompt else { return }
                    let title = store.groupTitleDraft
                    Task { await store.renameGroup(group, newTitle: title, client: workspace.client) }
                }
                .disabled(!hasTitle)
                Button(GoatL10n.string(.actionCancel, locale: language), role: .cancel) {}
            }
            .alert(text("Delete thread group?", "스레드 그룹을 삭제할까요?"),
                   isPresented: presented { if case .delete = $0 { true } else { false } }, presenting: store.groupPrompt) { prompt in
                Button(text("Delete", "삭제"), role: .destructive) {
                    guard case .delete(let group) = prompt else { return }
                    Task { await store.deleteGroup(group, client: workspace.client) }
                }
                Button(GoatL10n.string(.actionCancel, locale: language), role: .cancel) {}
            } message: { prompt in
                if case .delete(let group) = prompt {
                    Text(text("“\(group.displayTitle(locale: language))” is removed. Its threads stay in the list.",
                              "“\(group.displayTitle(locale: language))” 그룹이 삭제됩니다. 스레드는 목록에 남습니다."))
                }
            }
            .alert(text("Thread groups", "스레드 그룹"), isPresented: Binding(
                get: { store.groupErrorMessage != nil }, set: { if !$0 { store.groupErrorMessage = nil } }
            )) {
                Button(text("OK", "확인"), role: .cancel) {}
            } message: {
                Text(store.groupErrorMessage ?? "")
            }
    }
}

/// Title and close button shared by the organize sheets.
struct ThreadOrganizeSheetHeader: View {
    /// List rows of these sheets line up with the title.
    static let rowInsets = EdgeInsets(top: 0, leading: GoatTokens.Layout.screenHorizontalPadding, bottom: 0, trailing: 6)

    @Environment(\.goatPalette) private var palette
    let title: String
    var subtitle: String?
    var subtitleLineLimit = 1
    let closeLabel: String
    let onClose: () -> Void
    /// A second button beside Close.
    var action: Action?

    struct Action {
        let label: String
        let systemImage: String
        let isEnabled: Bool
        let run: () -> Void
    }

    var body: some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                    .accessibilityAddTraits(.isHeader)
                if let subtitle {
                    Text(subtitle)
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(subtitleLineLimit)
                }
            }
            Spacer(minLength: 12)
            if let action {
                button(action.systemImage, label: action.label, run: action.run)
                    .disabled(!action.isEnabled)
                    .opacity(action.isEnabled ? 1 : 0.5)
            }
            button("xmark", label: closeLabel, run: onClose)
        }
        .padding(.leading, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.trailing, 6)
        .padding(.vertical, 8)
    }

    private func button(_ systemImage: String, label: String, run: @escaping () -> Void) -> some View {
        Button(action: run) {
            Image(systemName: systemImage)
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(palette.foreground.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .contentShape(Circle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .accessibilityLabel(label)
    }
}

/// Web `ThreadParentPicker`: search the threads this one may move under.
struct ThreadParentPickerSheet: View {
    static let pageSize = 50

    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let source: ThreadSummary
    let threads: [ThreadSummary]
    let onClose: () -> Void
    let onPick: (ThreadSummary) -> Void
    @State private var query = ""
    @State private var limit = Self.pageSize

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let matches = ThreadParentRules.candidates(for: source, in: threads, query: query)
        VStack(spacing: 0) {
            ThreadOrganizeSheetHeader(
                title: ThreadOrganizeCopy.moveUnder(language).replacingOccurrences(of: "…", with: ""), subtitle: source.title,
                closeLabel: GoatL10n.string(.actionClose, locale: language), onClose: onClose
            )
            ThreadsSearchField(text: $query)
            List {
                if matches.isEmpty {
                    Text(query.isEmpty
                        ? ThreadOrganizeCopy.text("No other thread on this machine can hold it.", "이 컴퓨터에 옮길 수 있는 다른 스레드가 없습니다.", language)
                        : ThreadOrganizeCopy.text("No threads match.", "일치하는 스레드가 없습니다.", language))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowInsets(ThreadOrganizeSheetHeader.rowInsets)
                        .listRowSeparator(.hidden)
                        .listRowBackground(Color.clear)
                }
                ForEach(matches.prefix(limit)) { thread in
                    Button { onPick(thread) } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(GoatThreadTitle.display(thread.title)).font(.body).foregroundStyle(palette.foreground.color).lineLimit(1)
                            if !thread.projectName.isEmpty {
                                Text(thread.projectName).font(.footnote).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                            }
                        }
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .listRowInsets(ThreadOrganizeSheetHeader.rowInsets)
                    .listRowBackground(Color.clear)
                }
                if matches.count > limit {
                    Button(ThreadOrganizeCopy.text("Show more", "더 보기", language)) { limit += Self.pageSize }
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .listRowInsets(ThreadOrganizeSheetHeader.rowInsets)
                        .listRowBackground(Color.clear)
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
        }
        .background(RNWorkspaceSurfaces.listCanvas(for: palette).color.ignoresSafeArea())
        .onChange(of: query) { _, _ in limit = Self.pageSize }
        .presentationDetents([.medium, .large])
    }
}
