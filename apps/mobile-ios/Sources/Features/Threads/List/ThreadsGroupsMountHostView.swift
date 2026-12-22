import SwiftUI

/// Live attention and thread groups above the thread list, and above the empty state. New group shows as soon as a
/// machine can keep one, so the first group can be made here. Both step aside for search results.
struct ThreadsGroupsMountHostView: View {
    let viewModel: ThreadsViewModel
    let workspace: WorkspaceViewModel
    let threads: [ThreadSummary]
    let onOpenThread: (ThreadSummary) -> Void
    @Environment(\.workspaceTabActive) private var isTabActive

    /// A hidden tab keeps its frozen list.
    private var knownThreads: [ThreadSummary] {
        isTabActive ? Self.known(workspace: workspace.threads, listed: threads) : threads
    }

    /// Every thread the phone knows. The list the tab draws leaves out other machines, later pages and folded bot work,
    /// and an event or a member on one of those still needs its thread's state.
    static func known(workspace: [ThreadSummary], listed: [ThreadSummary]) -> [ThreadSummary] {
        var seen = Set<String>()
        return (workspace + listed).filter { seen.insert($0.id).inserted }
    }

    var body: some View {
        let store = viewModel.groupsAndAttention
        let known = knownThreads
        let searching = viewModel.isSearchPresented && !viewModel.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let events = searching ? [] : ThreadAttentionProjection.visible(
            events: store.attentionEvents, replayedIDs: store.replayedAttentionEventIDs, threads: known
        )
        let sections = searching ? [] : viewModel.resolvedThreadGroupSections(threads: known)
        let createIn = searching ? nil : store.creationEnvironmentID(selected: viewModel.selectedMachineID)
        if !events.isEmpty || !sections.isEmpty || createIn != nil {
            VStack(alignment: .leading, spacing: 0) {
                ThreadLiveAttentionStripView(
                    events: events,
                    onOpenThread: open,
                    onDismiss: { store.dismissAttention(through: $0) }
                )
                if !sections.isEmpty || createIn != nil {
                    ThreadGroupsSectionListView(
                        sections: sections,
                        onSelectThread: onOpenThread,
                        onCreateGroup: createIn.map { environmentID in { store.promptForNewGroup(environmentID: environmentID, thread: nil) } },
                        onRenameGroup: { store.promptToRename($0) },
                        onDeleteGroup: { store.groupPrompt = .delete($0) }
                    )
                }
            }
        }
    }

    private func open(_ event: ThreadAttentionEventRecord) {
        viewModel.groupsAndAttention.dismissAttention(through: event)
        if let match = knownThreads.first(where: { $0.id == event.scopedThreadID }) {
            onOpenThread(match)
        } else {
            _ = workspace.navigator.navigate(
                .thread(.existing(GoatThreadRef(environmentId: event.environmentID, threadId: event.threadID)))
            )
        }
    }
}

/// Keeps the group and attention subscriptions running and presents the group prompts, the parent picker and Arrange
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
        viewModel.syncThreadGroupsAndAttention(client: workspace.client, connectedMachineIDs: onlineMachineIDs)
    }

    func body(content: Content) -> some View {
        @Bindable var store = viewModel.groupsAndAttention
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
            .sheet(isPresented: $store.isArrangePresented) {
                ArrangeThreadsSheetView(viewModel: viewModel, workspace: workspace, refresh: refresh,
                                        onClose: { store.isArrangePresented = false })
                    .environment(\.goatPalette, palette)
            }
    }
}

/// New group, rename, delete and failure prompts.
private struct ThreadGroupPrompts: ViewModifier {
    @Bindable var store: ThreadsGroupsAndAttentionStore
    let workspace: WorkspaceViewModel
    let language: Locale

    private var hasTitle: Bool { !store.groupTitleDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    private func text(_ english: String, _ korean: String) -> String { ThreadOrganizeCopy.text(english, korean, language) }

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
                if case .create(let environmentID, let thread) = prompt {
                    if let thread {
                        Text(text("Starts with “\(thread.title)”.", "“\(thread.title)” 스레드로 시작합니다."))
                    } else if workspace.machines.count > 1, let machine = workspace.machines.first(where: { $0.id == environmentID }) {
                        Text(text("Kept on \(machine.name).", "\(machine.name)에 저장됩니다."))
                    }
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
                Button("OK", role: .cancel) {}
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
    let closeLabel: String
    let onClose: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                    .accessibilityAddTraits(.isHeader)
                if let subtitle {
                    Text(subtitle)
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 8)
            Button(action: onClose) {
                Image(systemName: "xmark")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(palette.foreground.color)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Circle())
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .accessibilityLabel(closeLabel)
        }
        .padding(.leading, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.trailing, 6)
        .padding(.vertical, 8)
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
                            Text(thread.title).font(.body).foregroundStyle(palette.foreground.color).lineLimit(1)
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
