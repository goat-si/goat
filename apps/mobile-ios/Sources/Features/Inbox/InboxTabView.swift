import SwiftUI

/// RN `apps/mobile/src/features/workspace/InboxTabScreen.tsx`.
/// Header clock opens the decision inbox when that route exists. There is no pull to refresh.
public struct InboxTabView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.workspaceTabActive) private var isTabActive
    @Bindable public var workspace: WorkspaceViewModel
    @State private var viewModel: InboxViewModel
    @State private var firstAnswer = InboxFirstAnswerModel()
    private let routes: InboxRoutes

    public init(workspace: WorkspaceViewModel) {
        self.init(workspace: workspace, routes: nil, viewModel: InboxViewModel())
    }

    public init(
        workspace: WorkspaceViewModel,
        routes: InboxRoutes? = nil,
        viewModel: InboxViewModel
    ) {
        self.workspace = workspace
        self.routes = routes ?? InboxRoutes.workspaceDefault(workspace)
        self._viewModel = State(initialValue: viewModel)
    }

    public var body: some View {
        let active = isTabActive
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        // Gate hidden-tab queue sorting/filtering/diffing on `workspaceTabActive` while keeping
        // lifecycle flush modifiers attached so switching away from Inbox still flushes staged decisions.
        // S3-02: always exclude offline/disconnected hosts from Inbox items, badge, and Focus/Grouped counts.
        let machines = active ? workspace.machines : []
        let items = active ? inboxOrderedQueue(inboxLiveItems(workspace.inboxItems, machines: machines)) : []
        let liveNeedsYouCount = inboxNeedsYouCount(items: workspace.inboxItems, machines: workspace.machines)
        let loading = active ? (workspace.loadPhase == .loading || firstAnswer.isWaiting) : false
        let machineFilter = active ? inboxMachineFilter(routes: routes, localSelection: viewModel.selectedMachineID) : nil
        let machineScopedItems = active ? inboxMachineScopedQueue(
            items: items,
            machines: machines,
            machineID: machineFilter
        ) : []
        let waiting = active ? inboxQueueWaitingCount(items: machineScopedItems) : 0
        let countLabel = active ? inboxCountLine(
            isPartial: loading,
            queueCount: machineScopedItems.count,
            waitingCount: waiting,
            locale: effectiveLocale
        ) : nil
        let filtered = active ? shownItems(items, machines: machines, machineFilter: machineFilter) : []

        VStack(spacing: 0) {
            WorkspaceTabHeader(
                accountInitials: workspace.accountInitials,
                trailingSymbol: "clock",
                trailingAccessibilityLabel: MobileFeatureL10n.string(.inboxDecisionHistory, locale: effectiveLocale),
                onAccountTap: { workspace.presentAccountMenu() },
                onTrailingTap: { routes.openDecisionInbox?() }
            ) {
                HStack(spacing: 8) {
                    Text(GoatL10n.string(.inboxTitle, locale: effectiveLocale))
                        .font(GoatTokens.Typography.headerTitle)
                        .foregroundStyle(palette.foreground.color)
                    if liveNeedsYouCount > 0 {
                        Text("\(liveNeedsYouCount)")
                            .goatScaledFont(size: 12, weight: .semibold)
                            .foregroundStyle(palette.primaryForeground.color)
                            .goatTabularDigits()
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .frame(minWidth: 22)
                            .background(palette.primary.color)
                            .clipShape(Capsule())
                            .accessibilityLabel(
                                GoatL10n.format(.adaptivePendingBadge, locale: effectiveLocale, liveNeedsYouCount)
                            )
                    }
                }
            }

            if items.isEmpty && !loading {
                InboxEmptyState()
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 14) {
                        countAndMode(countLabel: countLabel, queueCount: machineScopedItems.count)
                            .padding(.horizontal, 16)
                        let showsFilters = inboxFilterStripVisible(queueCount: items.count, machineCount: machines.count)
                        if showsFilters || !viewModel.searchQuery.isEmpty {
                            ThreadsSearchField(text: $viewModel.searchQuery, placeholder: InboxSearchCopy.placeholder(effectiveLocale),
                                               focusesOnAppear: false)
                                .padding(.bottom, -8)
                                .accessibilityIdentifier("inbox-search")
                        }
                        if showsFilters {
                            filterStrip(items: machineScopedItems, machines: machines, machineFilter: machineFilter)
                        }
                        LazyVStack(alignment: .leading, spacing: 14) {
                            if loading && items.isEmpty {
                                InboxLoadingSkeleton()
                            } else if loading {
                                Text("Checking more requests…")
                                    .goatScaledFont(size: 12)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .padding(.horizontal, 12)
                                    .frame(minHeight: 32)
                                    .background(RNWorkspaceSurfaces.rnGroupedCard(for: palette))
                                    .clipShape(Capsule())
                                    .overlay {
                                        Capsule().stroke(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                                    }
                            }
                            if filtered.isEmpty && !items.isEmpty {
                                let recovery = viewModel.isSearching ? InboxSearchCopy.noMatch(effectiveLocale) : inboxNoMatchRecoveryAction(
                                    machineFilter: machineFilter,
                                    machineScopedCount: machineScopedItems.count,
                                    kindFilter: viewModel.kindFilter,
                                    locale: effectiveLocale
                                )
                                VStack(alignment: .leading, spacing: 10) {
                                    VStack(alignment: .leading, spacing: 4) {
                                        Text(recovery.title)
                                            .goatScaledFont(size: 15, weight: .semibold)
                                            .foregroundStyle(palette.foreground.color)
                                        Text(recovery.detail)
                                            .goatScaledFont(size: 14)
                                            .foregroundStyle(palette.foregroundMuted.color)
                                    }
                                    Button {
                                        if viewModel.isSearching {
                                            viewModel.searchQuery = ""
                                            return
                                        }
                                        if recovery.clearsMachineFilter {
                                            routes.clearMachineFilter?()
                                            viewModel.selectedMachineID = nil
                                        }
                                        viewModel.kindFilter = .all
                                    } label: {
                                        Text(recovery.buttonTitle)
                                            .goatScaledFont(size: 13, weight: .semibold)
                                            .foregroundStyle(palette.primaryForeground.color)
                                            .padding(.horizontal, 14)
                                            .frame(minHeight: 36)
                                            .background(palette.primary.color, in: Capsule())
                                    }
                                    .buttonStyle(.plain)
                                }
                                .padding(20)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(RNWorkspaceSurfaces.rnGroupedCard(for: palette))
                                .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
                                .overlay {
                                    RoundedRectangle(cornerRadius: 20, style: .continuous)
                                        .stroke(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                                }
                            } else if viewModel.viewMode == .focus {
                                let shown = Set(filtered.map(\.id))
                                if let focus = viewModel.focusedItem(in: machineScopedItems, matching: { shown.contains($0.id) }) {
                                    InboxFocusView(
                                        viewModel: viewModel,
                                        item: focus.item,
                                        position: focus.position,
                                        total: focus.total,
                                        threadLabel: resolvedInboxThreadLabel(for: focus.item),
                                        machineLabel: inboxMachineKey(for: focus.item, machines: machines).label,
                                        queue: machineScopedItems,
                                        shownIDs: shown,
                                        routes: routes,
                                        client: workspace.client,
                                        onRefresh: { await workspace.refresh() },
                                        onOpenThread: { openThread(focus.item) }
                                    )
                                }
                            } else {
                                groupedList(filtered: filtered, machines: machines)
                            }
                            if let error = viewModel.actionErrorMessage {
                                Text(error)
                                    .goatScaledFont(size: 12)
                                    .foregroundStyle(palette.danger.color)
                            }
                        }
                        .padding(.horizontal, 16)
                    }
                    .padding(.top, 6)
                    .padding(.bottom, 24)
                }
                #if os(iOS)
                .scrollDismissesKeyboard(.immediately)
                #endif
            }
        }
        .modifier(InboxFirstAnswerObserver(model: firstAnswer, workspace: workspace))
        .background(RNWorkspaceSurfaces.listCanvas(for: palette).color.ignoresSafeArea())
        // RN renders the inbox body only while it is visible (`inboxVisible = focused && tabActive`,
        // InboxTabScreen.tsx:337,392-404), so a tab switch or a screen pushed on top unmounts it and flushes
        // every staged decision (:507-525). Tabs stay mounted here, so the flush follows visibility.
        .onChange(of: isOnScreen) { _, visible in
            if !visible { Task { await viewModel.inboxHidden() } }
        }
        .onDisappear {
            Task { await viewModel.inboxHidden() }
        }
    }

    private var isOnScreen: Bool {
        let navigator = workspace.navigator
        return isTabActive && inboxIsOnScreen(
            activeSlotIsInbox: navigator.activeSlot == .tab(.inbox),
            pushedRouteCount: navigator.path.count,
            presentationCount: navigator.presentations.count,
            usesColumns: navigator.usesColumns
        )
    }

    /// The requests the machine, type and search filters show.
    func shownItems(_ items: [InboxDecisionItem], machines: [MachineSummary], machineFilter: String?) -> [InboxDecisionItem] {
        let filtered = inboxFilteredQueue(items: items, machines: machines, machineID: machineFilter, kindID: viewModel.kindFilter.chipID)
        guard viewModel.isSearching else { return filtered }
        return filtered.filter { item in
            inboxMatchesSearch(item, query: viewModel.searchQuery, threadLabel: resolvedInboxThreadLabel(for: item),
                               machineLabel: inboxMachineKey(for: item, machines: machines).label)
        }
    }

    private func resolvedInboxThreadLabel(for item: InboxDecisionItem) -> String {
        if let title = workspace.threadTitle(forID: item.threadID)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !title.isEmpty {
            return title
        }
        return inboxThreadLabel(for: item, threads: [])
    }

    private func countAndMode(countLabel: String?, queueCount: Int) -> some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        return HStack {
            if let countLabel {
                Text(countLabel)
                    .goatScaledFont(size: 14, weight: .medium)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
            Spacer(minLength: 8)
            if inboxShowsModeSwitch(queueCount: queueCount) {
                HStack(spacing: 0) {
                    ForEach(InboxViewMode.allCases) { mode in
                        let active = viewModel.viewMode == mode
                        let title = mode.localizedTitle(locale: effectiveLocale)
                        Button {
                            viewModel.viewMode = mode
                        } label: {
                            Text(title)
                                .goatScaledFont(size: 13, weight: active ? .semibold : .medium)
                                .foregroundStyle(active ? palette.foreground.color : palette.foregroundMuted.color)
                                .padding(.horizontal, 14)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .background(active ? RNWorkspaceSurfaces.rnCard(for: palette) : Color.clear)
                                .clipShape(Capsule())
                        }
                        .buttonStyle(.plain)
                        // RN accessibilityRole "tab" with accessibilityState selected and the mode's label, testID
                        // inbox-mode-<mode> (InboxTabScreen.tsx:860-895).
                        .accessibilityLabel(title)
                        .accessibilityIdentifier("inbox-mode-\(mode.rawValue.lowercased())")
                        .accessibilityAddTraits(active ? [.isSelected] : [])
                    }
                }
                .accessibilityElement(children: .contain)
                .padding(2)
                .background(RNWorkspaceSurfaces.rnGroupedCard(for: palette))
                .clipShape(Capsule())
                .overlay {
                    Capsule().stroke(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                }
            }
        }
    }

    private func filterStrip(
        items: [InboxDecisionItem],
        machines: [MachineSummary],
        machineFilter: String?
    ) -> some View {
        let machineName = inboxMachinePillName(filter: machineFilter, machines: machines)
        return ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                // RN compact MachinePill (InboxTabScreen.tsx:906-919): the shared native machine pill. With no machine
                // it leads only to Add Environment, so it is hidden until that screen is registered.
                if !(machines.isEmpty && !routes.addEnvironmentAvailable()) {
                WorkspaceMachinePill(
                    machine: nil,
                    machines: machines,
                    selectedMachineName: machineName,
                    needsYouCount: inboxQueueWaitingCount(items: items),
                    isActive: machineFilter != nil
                ) {
                    if machines.isEmpty {
                        routes.openAddEnvironment?()
                    } else {
                        routes.openMachines?()
                    }
                }
                }

                ForEach(InboxKindFilter.allCases) { filter in
                    let count = filter == .all
                        ? items.count
                        : items.filter { filter.matches($0.kind) }.count
                    if filter == .all || count > 0 {
                        let active = viewModel.kindFilter == filter
                        Button {
                            viewModel.kindFilter = filter
                        } label: {
                            InboxKindChipLabel(
                                title: filter.localizedLabel(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                                count: count, isActive: active
                            )
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(active ? .isSelected : [])
                    }
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 2)
        }
        .scrollClipDisabled()
    }

    private func groupedList(filtered: [InboxDecisionItem], machines: [MachineSummary]) -> some View {
        let groups = inboxMachineGroups(items: filtered, machines: machines)
        return VStack(spacing: 12) {
            ForEach(groups) { group in
                InboxMachineCard(label: group.label, count: group.items.count) {
                    ForEach(Array(group.items.enumerated()), id: \.element.id) { index, item in
                        if index > 0 {
                            // RN border-t border-border-subtle between rows (InboxTabScreen.tsx:1273,1320).
                            Rectangle()
                                .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
                                .frame(height: GoatTokens.Layout.borderWidth)
                        }
                        if let undo = viewModel.stagedUndoLabels[item.id] {
                            InboxUndoRow(title: inboxItemTitle(item), undoLabel: undo) {
                                viewModel.undoStaged(itemID: item.id)
                            }
                        } else {
                            VStack(spacing: 0) {
                                InboxRowHeader(
                                    title: inboxItemTitle(item),
                                    subtitle: "\(inboxKindLabel(for: item)) · \(resolvedInboxThreadLabel(for: item))",
                                    accessibilityLabel: "\(inboxItemTitle(item)), \(inboxKindLabel(for: item))",
                                    isExpanded: viewModel.expandedItemID == item.id
                                ) {
                                    viewModel.toggleRow(item.id)
                                }
                                if viewModel.expandedItemID != item.id, let error = viewModel.itemErrors[item.id] {
                                    Text(error)
                                        .goatScaledFont(size: 12)
                                        .foregroundStyle(palette.danger.color)
                                        .padding(.horizontal, 16)
                                        .padding(.bottom, 12)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                }
                                if viewModel.expandedItemID == item.id {
                                    InboxExpandedBody(
                                        viewModel: viewModel,
                                        item: item,
                                        queue: group.items,
                                        routes: routes,
                                        client: workspace.client,
                                        onRefresh: { await workspace.refresh() },
                                        onOpenThread: { openThread(item) }
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    private func openThread(_ item: InboxDecisionItem) {
        switch viewModel.resolveThreadOpen(for: item, in: workspace.snapshot) {
        case .resolved(let threadID, let machineID):
            routes.openThread(threadID, machineID)
        }
    }
}

/// A low capsule in a full touch target, as the machine chip beside it.
struct InboxKindChipLabel: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let count: Int
    let isActive: Bool

    var body: some View {
        HStack(spacing: 6) {
            Text(title)
                .goatScaledFont(size: 13, weight: .medium)
                .foregroundStyle(isActive ? palette.primaryForeground.color : palette.foreground.color)
            Text("\(count)")
                .goatScaledFont(size: 13)
                .foregroundStyle(isActive ? palette.primaryForeground.color : palette.foregroundMuted.color)
                .goatTabularDigits()
        }
        .padding(.horizontal, 14)
        .frame(minHeight: 34)
        .background(isActive ? palette.primary.color : RNWorkspaceSurfaces.rnGroupedCard(for: palette))
        .clipShape(Capsule())
        .overlay {
            if !isActive {
                Capsule().stroke(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            }
        }
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
    }
}
