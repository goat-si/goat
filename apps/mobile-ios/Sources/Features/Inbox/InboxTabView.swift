import SwiftUI

/// Exact 1:1 RN `InboxTabScreen` rebuild:
/// - `WorkspaceTabHeader` (`AccountAvatar` | `"Inbox"` + `bg-primary` count capsule | `clock` "Decision history", NO bottom divider)
/// - Pending count + `Grouped | Focus` segmented pill toggle (`InboxTabScreen.tsx:842-896`)
/// - Single compact capsule filter strip with trailing fade: Machine selector + Request-kind menu + Priority bucket capsules (`PHIL-04` invariant silhouette)
/// - `20pt` rounded `PendingApprovalCard` / `DecisionDurableCard` (`cardAlt`), `16pt` plain custom answer `TextField`, borderless tonal option tiles, crisp pill CTAs.
public struct InboxTabView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var workspace: WorkspaceViewModel
    @State private var viewModel = InboxViewModel()
    @State private var isHistorySheetPresented = false

    public init(workspace: WorkspaceViewModel) {
        self.workspace = workspace
    }

    public var body: some View {
        let allItems = workspace.snapshot?.inboxItems ?? []
        let machines = workspace.snapshot?.machines ?? []

        VStack(spacing: 0) {
            WorkspaceTabHeader(
                accountInitials: workspace.accountInitials,
                trailingSymbol: "clock",
                trailingAccessibilityLabel: "Decision history",
                onAccountTap: { workspace.presentAccountMenu() },
                onTrailingTap: { isHistorySheetPresented = true }
            ) {
                HStack(spacing: 8) {
                    Text("Inbox")
                        .font(GoatTokens.Typography.headerTitle)
                        .foregroundStyle(palette.foreground.color)
                    if workspace.needsYouCount > 0 {
                        Text("\(workspace.needsYouCount)")
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(palette.primaryForeground.color)
                            .goatTabularDigits()
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .frame(minWidth: 22)
                            .background(palette.primary.color)
                            .clipShape(Capsule())
                            .accessibilityLabel("\(workspace.needsYouCount) pending")
                    }
                }
            }

            // RN Count + Grouped / Focus view mode toggle row (InboxTabScreen.tsx:842-896)
            countAndModeRow(items: allItems)

            // RN Machine + Kind + Priority filter strip with trailing fade (unconditional for PHIL-04)
            bucketFilterBar(items: allItems, machines: machines)

            if let error = viewModel.actionErrorMessage {
                HStack(spacing: 8) {
                    Image(systemName: "exclamationmark.circle")
                        .foregroundStyle(palette.danger.color)
                        .accessibilityHidden(true)
                    Text(error)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.danger.color)
                    Spacer()
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.vertical, 8)
            }

            content
        }
        .background(palette.screen.color)
        .sheet(isPresented: $isHistorySheetPresented) {
            InboxDecisionHistorySheet(
                items: allItems,
                unreadCount: viewModel.unreadCount(in: allItems),
                onMarkAllRead: {
                    Task {
                        if await viewModel.markAllRead(using: workspace.client) {
                            await workspace.refresh()
                        }
                    }
                },
                onOpenThread: { item in
                    isHistorySheetPresented = false
                    openInboxItemThread(item)
                }
            )
            .environment(\.goatPalette, palette)
        }
    }

    private func countAndModeRow(items: [InboxDecisionItem]) -> some View {
        let countLabel: String = {
            if workspace.needsYouCount > 0 {
                return "\(workspace.needsYouCount) need you"
            }
            if !items.isEmpty {
                return "\(items.count) with agents"
            }
            return "All caught up"
        }()

        return HStack(alignment: .center, spacing: 8) {
            Text(countLabel)
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .goatTabularDigits()

            Spacer(minLength: 8)

            HStack(spacing: 2) {
                ForEach(InboxViewMode.allCases) { mode in
                    let isActive = viewModel.viewMode == mode
                    Button {
                        withAnimation(.snappy(duration: 0.18)) {
                            viewModel.viewMode = mode
                        }
                    } label: {
                        Text(mode.rawValue)
                            .font(.system(size: 12, weight: isActive ? .semibold : .medium))
                            .foregroundStyle(isActive ? palette.foreground.color : palette.foregroundMuted.color)
                            .padding(.horizontal, 12)
                            .padding(.vertical, 6)
                            .background(isActive ? palette.card.color : Color.clear)
                            .clipShape(Capsule())
                            .frame(minHeight: 32)
                            .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(isActive ? .isSelected : [])
                }
            }
            .padding(2)
            .background(palette.groupedCard.color)
            .clipShape(Capsule())
            .overlay(
                Capsule()
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.top, 2)
        .padding(.bottom, 4)
    }

    /// Exact RN single compact capsule filter strip with machine selector, kind selector, and priority pills.
    private func bucketFilterBar(items: [InboxDecisionItem], machines: [MachineSummary]) -> some View {
        let snapshot = workspace.snapshot
        let onlineCount = machines.filter { $0.status == .online }.count
        let machineLabel: String = {
            guard !machines.isEmpty else { return "Pair machine" }
            let selectedName = viewModel.selectedMachineID.flatMap { id in
                machines.first(where: { $0.id == id })?.name ?? id
            }
            let name = selectedName ?? "All machines"
            return "\(name) · \(onlineCount)/\(machines.count)"
        }()
        let machineDotColor: Color = {
            guard !machines.isEmpty else { return palette.iconMuted.color }
            if workspace.needsYouCount > 0 { return palette.attention.color }
            return onlineCount > 0 ? palette.statusOnline.color : palette.iconMuted.color
        }()

        return ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                // Machine selector menu pill (RN InboxTabScreen.tsx:906-919, exact machineID match)
                Menu {
                    Button {
                        viewModel.selectedMachineID = nil
                        viewModel.focusIndex = 0
                    } label: {
                        if viewModel.selectedMachineID == nil {
                            Label("All machines", systemImage: "checkmark")
                        } else {
                            Text("All machines")
                        }
                    }
                    ForEach(machines) { machine in
                        Button {
                            viewModel.selectedMachineID = machine.id
                            viewModel.focusIndex = 0
                        } label: {
                            if viewModel.selectedMachineID == machine.id {
                                Label(machine.name, systemImage: "checkmark")
                            } else {
                                Text(machine.name)
                            }
                        }
                    }
                } label: {
                    RNCompactChip(
                        label: machineLabel,
                        isSelected: viewModel.selectedMachineID != nil,
                        trailingSymbol: "chevron.down",
                        isDisabled: machines.count <= 1
                    ) {
                        HStack(spacing: 6) {
                            Circle()
                                .fill(machineDotColor)
                                .frame(width: 8, height: 8)
                                .accessibilityHidden(true)
                            Image(systemName: viewModel.selectedMachineID == nil && machines.count > 1 ? "server.rack" : "laptopcomputer")
                                .font(.system(size: 13, weight: .medium))
                                .foregroundStyle(
                                    viewModel.selectedMachineID != nil
                                        ? palette.primaryForeground.color
                                        : palette.iconMuted.color
                                )
                                .accessibilityHidden(true)
                        }
                    }
                }
                .menuStyle(.button)
                .buttonStyle(.plain)
                .menuIndicator(.hidden)
                .disabled(machines.count <= 1)
                .accessibilityLabel("Inbox machine filter")
                .accessibilityValue(machineLabel)

                // Request-kind filter menu pill (RN InboxTabScreen.tsx:920-955)
                Menu {
                    ForEach(InboxKindFilter.allCases) { kind in
                        let kindCount = viewModel.count(for: kind, in: items, snapshot: snapshot)
                        Button {
                            viewModel.kindFilter = kind
                            viewModel.focusIndex = 0
                        } label: {
                            if viewModel.kindFilter == kind {
                                Label("\(kind.rawValue) (\(kindCount))", systemImage: "checkmark")
                            } else {
                                Text("\(kind.rawValue) (\(kindCount))")
                            }
                        }
                    }
                } label: {
                    RNCompactChip(
                        label: viewModel.kindFilter.rawValue,
                        isSelected: viewModel.kindFilter != .all,
                        trailingSymbol: "chevron.down"
                    )
                }
                .menuStyle(.button)
                .buttonStyle(.plain)
                .menuIndicator(.hidden)
                .accessibilityLabel("Inbox request type filter")
                .accessibilityValue(viewModel.kindFilter.rawValue)

                // Priority bucket capsules
                inboxFilterPill(
                    title: "All",
                    count: items.filter { viewModel.matchesMachineAndKind($0, in: snapshot) }.count,
                    isSelected: viewModel.filterSelection == .allBuckets
                ) {
                    viewModel.filterSelection = .allBuckets
                    viewModel.focusIndex = 0
                }
                ForEach(InboxPriorityBucket.allCases) { bucket in
                    inboxFilterPill(
                        title: bucket.rawValue,
                        count: viewModel.count(for: bucket, in: items, snapshot: snapshot),
                        isSelected: viewModel.filterSelection == .bucket(bucket)
                    ) {
                        viewModel.filterSelection = .bucket(bucket)
                        viewModel.focusIndex = 0
                    }
                }
            }
            .padding(.leading, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.trailing, 28)
            .padding(.top, 2)
            .padding(.bottom, 8)
        }
        .mask(
            HStack(spacing: 0) {
                Color.black
                LinearGradient(
                    colors: [.black, .clear],
                    startPoint: .leading,
                    endPoint: .trailing
                )
                .frame(width: 24)
            }
        )
    }

    private func inboxFilterPill(
        title: String,
        count: Int,
        isSelected: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 5) {
                Text(title)
                    .font(.system(size: 13, weight: .medium))
                    .lineLimit(1)
                Text("\(count)")
                    .font(.system(size: 12, weight: isSelected ? .semibold : .regular))
                    .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
            .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foreground.color)
            .padding(.horizontal, 12)
            .padding(.vertical, 7)
            .background(isSelected ? palette.primary.color : palette.groupedCard.color)
            .clipShape(Capsule())
            .overlay(
                Capsule()
                    .strokeBorder(
                        isSelected ? Color.clear : palette.border.color,
                        lineWidth: GoatTokens.Layout.borderWidth
                    )
            )
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    @ViewBuilder
    private var content: some View {
        switch workspace.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Checking priority inbox", rowCount: 3)
        case .failed(let message):
            GoatErrorStateView(
                symbolName: "tray.fill",
                title: "Inbox unavailable",
                message: message,
                onRetry: { Task { await workspace.refresh() } }
            )
        case .loaded(let snapshot):
            let sections = viewModel.sections(from: snapshot.inboxItems, in: snapshot)
            if sections.isEmpty {
                let hasActiveFilters = viewModel.selectedMachineID != nil
                    || viewModel.kindFilter != .all
                    || viewModel.filterSelection != .allBuckets
                GoatEmptyStateView(
                    symbolName: "tray",
                    title: hasActiveFilters ? "No matching requests" : "Nothing needs you",
                    subtitle: hasActiveFilters
                        ? "Clear the machine or type filter to see all pending requests."
                        : "Approvals, questions, and sign-in codes from every machine land here.",
                    actionTitle: hasActiveFilters ? "Clear filters" : nil,
                    onAction: hasActiveFilters ? { viewModel.clearFilters() } : nil
                )
            } else if viewModel.viewMode == .focus, let focused = viewModel.focusedItem(in: snapshot.inboxItems, snapshot: snapshot) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        HStack(spacing: 8) {
                            Text(focused.item.bucket.rawValue)
                                .font(.system(size: 13, weight: .medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                            Spacer()
                            Text("\(focused.position) of \(focused.total)")
                                .font(.system(size: 12, weight: .medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .goatTabularDigits()
                        }
                        .padding(.horizontal, 4)

                        decisionCard(for: focused.item)

                        HStack(spacing: 8) {
                            if focused.total > 1 {
                                GoatCardActionButton("Next", systemImage: "arrow.right") {
                                    viewModel.advanceFocus(in: snapshot.inboxItems, snapshot: snapshot)
                                }
                            }
                            GoatCardActionButton("Open thread", systemImage: "arrow.up.right") {
                                openInboxItemThread(focused.item)
                            }
                            Spacer()
                        }
                    }
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.top, 4)
                    .padding(.bottom, 16)
                }
                .scrollIndicators(.hidden)
                .scrollDismissesKeyboard(.interactively)
                .refreshable {
                    await workspace.refresh()
                }
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 16) {
                        ForEach(sections) { section in
                            VStack(alignment: .leading, spacing: 10) {
                                InboxBucketSectionHeader(bucket: section.bucket, count: section.items.count)
                                ForEach(section.items) { item in
                                    decisionCard(for: item)
                                }
                            }
                        }
                    }
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.top, 4)
                    .padding(.bottom, 16)
                }
                .scrollIndicators(.hidden)
                .scrollDismissesKeyboard(.interactively)
                .refreshable {
                    await workspace.refresh()
                }
            }
        }
    }

    private func decisionCard(for item: InboxDecisionItem) -> some View {
        InboxDecisionCard(
            item: item,
            isBusy: viewModel.inFlightItemIDs.contains(item.id),
            answerDraft: Binding(
                get: { viewModel.draftAnswer(for: item.id) },
                set: { viewModel.setDraftAnswer($0, for: item.id) }
            ),
            onApprove: {
                Task {
                    if await viewModel.resolve(
                        item: item,
                        action: .approve,
                        using: workspace.client,
                        authorizer: workspace.biometricAuthorizer
                    ) {
                        await workspace.refresh()
                    }
                }
            },
            onDeny: {
                Task {
                    if await viewModel.resolve(
                        item: item,
                        action: .deny,
                        using: workspace.client,
                        authorizer: workspace.biometricAuthorizer
                    ) {
                        await workspace.refresh()
                    }
                }
            },
            onAnswer: { answer in
                Task {
                    if await viewModel.submitAnswer(itemID: item.id, answer: answer, using: workspace.client) {
                        await workspace.refresh()
                    }
                }
            },
            onSnooze: {
                Task {
                    if await viewModel.snooze(itemID: item.id, using: workspace.client) {
                        await workspace.refresh()
                    }
                }
            },
            onUnsnooze: {
                Task {
                    if await viewModel.unsnooze(itemID: item.id, using: workspace.client) {
                        await workspace.refresh()
                    }
                }
            },
            onMarkRead: {
                Task {
                    if await viewModel.markRead(itemID: item.id, using: workspace.client) {
                        await workspace.refresh()
                    }
                }
            },
            onOpenThread: {
                openInboxItemThread(item)
            }
        )
    }

    /// Opens an inbox item's linked thread with its exact disambiguated canonical machine ID, guarding ambiguity.
    private func openInboxItemThread(_ item: InboxDecisionItem) {
        switch viewModel.resolveThreadOpen(for: item, in: workspace.snapshot) {
        case .resolved(let threadID, let machineID):
            workspace.openThread(id: threadID, machineID: machineID)
        case .ambiguous(let message):
            viewModel.reportActionError(message)
        }
    }
}
