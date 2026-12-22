import SwiftUI

/// Collapsible Phase 3A manual thread groups section list (`U-P0-13`), adhering to `DESIGN.md`
/// tactile monochrome surfaces and EN/KO localization.
public struct ThreadGroupsSectionListView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let sections: [ResolvedThreadGroupSection]
    let onSelectThread: (ThreadSummary) -> Void
    let onCreateGroup: () -> Void
    let onRenameGroup: (ThreadGroupRecord) -> Void
    let onDeleteGroup: (ThreadGroupRecord) -> Void
    @State private var collapsedGroupIDs: Set<String> = []

    public init(
        sections: [ResolvedThreadGroupSection],
        onSelectThread: @escaping (ThreadSummary) -> Void,
        onCreateGroup: @escaping () -> Void,
        onRenameGroup: @escaping (ThreadGroupRecord) -> Void,
        onDeleteGroup: @escaping (ThreadGroupRecord) -> Void
    ) {
        self.sections = sections
        self.onSelectThread = onSelectThread
        self.onCreateGroup = onCreateGroup
        self.onRenameGroup = onRenameGroup
        self.onDeleteGroup = onDeleteGroup
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let isKo = GoatL10n.isKoreanLocale(effectiveLocale)
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Text(isKo ? "스레드 그룹" : "Thread groups")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(palette.foregroundMuted.color)
                Spacer()
                Button(action: onCreateGroup) {
                    Label(isKo ? "새 그룹" : "New group", systemImage: "folder.badge.plus")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 16)
            .padding(.top, 8)

            ForEach(sections) { section in
                let isCollapsed = collapsedGroupIDs.contains(section.id)
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 8) {
                        Button {
                            if isCollapsed {
                                collapsedGroupIDs.remove(section.id)
                            } else {
                                collapsedGroupIDs.insert(section.id)
                            }
                        } label: {
                            HStack(spacing: 6) {
                                Image(systemName: isCollapsed ? "chevron.right" : "chevron.down")
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(palette.foregroundMuted.color)
                                Text(section.group.displayTitle(locale: effectiveLocale))
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundStyle(palette.foreground.color)
                                    .lineLimit(1)
                                Text("\(section.threads.count)")
                                    .font(.caption.monospacedDigit())
                                    .foregroundStyle(palette.foregroundMuted.color)
                                if section.workingCount > 0 {
                                    Text(isKo ? "실행 중 \(section.workingCount)" : "\(section.workingCount) working")
                                        .font(.caption2.weight(.medium))
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                                if section.needsAttentionCount > 0 {
                                    Text(isKo ? "확인 필요 \(section.needsAttentionCount)" : "\(section.needsAttentionCount) needs you")
                                        .font(.caption2.weight(.semibold))
                                        .foregroundStyle(palette.warning.color)
                                }
                            }
                        }
                        .buttonStyle(.plain)
                        Spacer()
                        Menu {
                            Button(isKo ? "그룹 이름 변경" : "Rename group") {
                                onRenameGroup(section.group)
                            }
                            Button(isKo ? "그룹 삭제" : "Delete group", role: .destructive) {
                                onDeleteGroup(section.group)
                            }
                        } label: {
                            Image(systemName: "ellipsis")
                                .font(.caption.weight(.medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .padding(6)
                        }
                        .accessibilityLabel(isKo ? "그룹 옵션" : "Group options")
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 6)

                    if !isCollapsed {
                        if section.threads.isEmpty {
                            Text(isKo ? "이 그룹에 표시할 스레드가 없습니다." : "No threads in this group yet.")
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .padding(.horizontal, 28)
                                .padding(.bottom, 6)
                        } else {
                            ForEach(section.threads) { thread in
                                Button {
                                    onSelectThread(thread)
                                } label: {
                                    HStack(spacing: 8) {
                                        Text(thread.title)
                                            .font(.subheadline)
                                            .foregroundStyle(palette.foreground.color)
                                            .lineLimit(1)
                                        Spacer()
                                        if thread.status == .approval || thread.status == .input {
                                            Text(isKo ? "확인 필요" : "Needs you")
                                                .font(.caption2.weight(.semibold))
                                                .foregroundStyle(palette.warning.color)
                                        } else if thread.status == .working || thread.runState == .running {
                                            Text(isKo ? "실행 중" : "Working")
                                                .font(.caption2)
                                                .foregroundStyle(palette.foregroundMuted.color)
                                        }
                                    }
                                    .padding(.horizontal, 28)
                                    .padding(.vertical, 6)
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }
                }
                .background(palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .padding(.horizontal, 12)
            }
        }
    }
}

/// Compact live bot attention strip driven by `subscribe_attention` (`U-P0-13`).
public struct ThreadLiveAttentionStripView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let events: [ThreadAttentionEventRecord]
    let onOpenThread: (ThreadAttentionEventRecord) -> Void
    let onDismiss: (ThreadAttentionEventRecord) -> Void

    public init(
        events: [ThreadAttentionEventRecord],
        onOpenThread: @escaping (ThreadAttentionEventRecord) -> Void,
        onDismiss: @escaping (ThreadAttentionEventRecord) -> Void
    ) {
        self.events = events
        self.onOpenThread = onOpenThread
        self.onDismiss = onDismiss
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let isKo = GoatL10n.isKoreanLocale(effectiveLocale)
        if !events.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                ForEach(events.prefix(3)) { event in
                    HStack(spacing: 8) {
                        Image(systemName: symbolName(for: event.kind))
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(event.kind == .failed ? palette.danger.color : palette.warning.color)
                        Button {
                            onOpenThread(event)
                        } label: {
                            HStack(spacing: 6) {
                                Text(event.botName)
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(palette.foreground.color)
                                Text(event.kind.localizedLabel(locale: effectiveLocale))
                                    .font(.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .buttonStyle(.plain)
                        Button {
                            onDismiss(event)
                        } label: {
                            Image(systemName: "xmark")
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(isKo ? "알림 닫기" : "Dismiss attention")
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(palette.card.color)
                    .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 4)
        }
    }

    private func symbolName(for kind: ThreadAttentionKind) -> String {
        switch kind {
        case .approval: return "checkmark.shield"
        case .question: return "questionmark.circle"
        case .signIn: return "person.crop.circle.badge.exclamationmark"
        case .failed: return "exclamationmark.triangle"
        case .finished: return "checkmark.circle"
        case .unknown: return "bell"
        }
    }
}

/// Container mounting `ThreadLiveAttentionStripView` and `ThreadGroupsSectionListView`
/// inside `ThreadsTabView` while keeping `ThreadsTabView.swift` under the 800-line ratchet.
struct ThreadsTabGroupsAndAttentionContainerView: View {
    let viewModel: ThreadsViewModel
    let workspace: WorkspaceViewModel
    let resolvedThreads: [ThreadSummary]
    let resolvedMachines: [MachineSummary]
    let onOpenThread: (ThreadSummary) -> Void
    @State private var isCreateAlertPresented = false
    @State private var createGroupTitle = ""
    @State private var renamingGroup: ThreadGroupRecord?
    @State private var renameGroupTitle = ""

    private var onlineMachineIDs: [String] {
        resolvedMachines.filter { $0.status.countsAsOnline }.map(\.id).sorted()
    }

    var body: some View {
        let store = viewModel.groupsAndAttention
        let sections = viewModel.resolvedThreadGroupSections(threads: resolvedThreads)
        Group {
            if !store.attentionEvents.isEmpty {
                ThreadLiveAttentionStripView(
                    events: store.attentionEvents,
                    onOpenThread: openAttentionEvent,
                    onDismiss: { store.dismissAttentionEvent($0) }
                )
            }
            if !sections.isEmpty {
                ThreadGroupsSectionListView(
                    sections: sections,
                    onSelectThread: onOpenThread,
                    onCreateGroup: {
                        createGroupTitle = ""
                        isCreateAlertPresented = true
                    },
                    onRenameGroup: { group in
                        renameGroupTitle = group.title ?? ""
                        renamingGroup = group
                    },
                    onDeleteGroup: { group in
                        Task { _ = await store.deleteGroup(group, client: workspace.client) }
                    }
                )
            }
        }
        .task(id: onlineMachineIDs.joined(separator: ",")) {
            viewModel.syncThreadGroupsAndAttention(client: workspace.client, connectedMachineIDs: onlineMachineIDs)
        }
        .alert("New thread group", isPresented: $isCreateAlertPresented) {
            TextField("Group title", text: $createGroupTitle)
            Button("Create") {
                let title = createGroupTitle
                let envID = viewModel.selectedMachineID ?? onlineMachineIDs.first
                Task { _ = await store.createManualGroup(title: title, threads: [], environmentID: envID, client: workspace.client) }
            }
            Button("Cancel", role: .cancel) {}
        }
        .alert("Rename thread group", isPresented: Binding(get: { renamingGroup != nil }, set: { if !$0 { renamingGroup = nil } })) {
            TextField("Group title", text: $renameGroupTitle)
            Button("Save") {
                if let group = renamingGroup {
                    let title = renameGroupTitle
                    Task { _ = await store.renameGroup(group, newTitle: title, client: workspace.client) }
                }
                renamingGroup = nil
            }
            Button("Cancel", role: .cancel) { renamingGroup = nil }
        }
    }

    private func openAttentionEvent(_ event: ThreadAttentionEventRecord) {
        let scopedID = HostScopedThreadID.format(environmentID: event.environmentID, threadID: event.threadID)
        if let match = resolvedThreads.first(where: { $0.id == scopedID || $0.id == event.threadID }) {
            onOpenThread(match)
        } else {
            workspace.navigator.navigate(.thread(.existing(GoatThreadRef(environmentId: event.environmentID, threadId: event.threadID))))
        }
    }
}
