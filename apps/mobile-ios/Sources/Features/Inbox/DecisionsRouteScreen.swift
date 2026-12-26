import SwiftUI

// RN route Decisions (Stack.tsx:708-712, features/decisions/DecisionsRouteScreen.tsx): pending requests one at a time,
// built from the Inbox port (InboxViewModel focus queue and the kind bodies in InboxRowBodies.swift).
// Omitted because native carries no such data: the targeted handoff and origin-task routes (:75-86, :116-130) and
// remote_outdated thread rows (:168-170). InboxFeedGaps.swift has the unreadable threads and unlisted requests.

/// RN count line (DecisionsRouteScreen.tsx:200-205).
func decisionsCountLine(isPartial: Bool, queueCount: Int) -> String {
    if isPartial { return GoatL10n.sourceText("\(queueCount) loaded") }
    return queueCount == 1 ? GoatL10n.sourceText("1 decision waiting") : GoatL10n.sourceText("\(queueCount) decisions waiting")
}

/// RN "{environment} · {status}" (DecisionsRouteScreen.tsx:212-222).
func decisionsStatusLine(environment: String, position: Int, total: Int) -> String {
    "\(environment) · \(position > 0 ? GoatL10n.sourceText("\(position) of \(total)") : GoatL10n.sourceText("Checking decision"))"
}

/// RN DecisionInboxRow label (DecisionInboxRow.tsx:9-15): nil hides the row.
func decisionInboxRowLabel(waiting: Int, total: Int) -> String? {
    guard total > 0 else { return nil }
    if waiting > 0 { return waiting == 1 ? GoatL10n.sourceText("1 decision waiting") : GoatL10n.sourceText("\(waiting) decisions waiting") }
    return MobileFeatureL10n.format(.inboxWithAgentsCount, locale: GoatL10n.activeLocale, total)
}

enum DecisionsRouteContent: Equatable, Sendable {
    case loading
    case unattached
    case failed(String)
    case empty
    case queue
}

public struct DecisionsRouteScreen: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var workspace: WorkspaceViewModel
    @State private var viewModel = InboxViewModel()
    @State private var gaps = InboxFeedGapsSummary()
    private let routes: InboxRoutes

    public init(workspace: WorkspaceViewModel) {
        self.workspace = workspace
        routes = InboxRoutes.workspaceDefault(workspace)
    }

    /// What the screen draws for the workspace state. A bridge that is not attached cannot be retried, so it gets the
    /// not-attached notice; any other failed load is RN's load error with Retry.
    static func content(for loadState: WorkspaceLoadState, items: [InboxDecisionItem]) -> DecisionsRouteContent {
        switch loadState {
        case .idle, .loading:
            return .loading
        case .failed(let message):
            let unattached = GoatCoreError.coreBindingNotAttached(operation: "loadWorkspaceSnapshot").localizedDescription
            return message == unattached ? .unattached : .failed(message)
        case .loaded:
            return items.isEmpty ? .empty : .queue
        }
    }

    static func showsHistoryButton(_ navigator: GoatNavigator) -> Bool {
        navigator.canOpen(.settingsDecisionInbox)
    }

    public var body: some View {
        let machines = workspace.snapshot?.machines ?? []
        let items = inboxOrderedQueue(inboxLiveItems(workspace.snapshot?.inboxItems ?? [], machines: machines))
        Group {
            switch Self.content(for: workspace.loadState, items: items) {
            case .unattached:
                GoatUnattachedStateView(state: .decisionInbox)
            default:
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        intro
                        if case .loaded = workspace.loadState, !gaps.isEmpty {
                            InboxFeedGapsView(
                                summary: gaps,
                                onOpenThread: { routes.openThread($0.threadID, $0.machineID) },
                                onRetry: retryGaps
                            )
                        }
                        stateContent(items: items)
                    }
                    .padding(.horizontal, 16)
                    .padding(.top, 16)
                    .padding(.bottom, 24)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(
            GoatL10n.string(.settingsDecisions, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        )
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .onDisappear { Task { await viewModel.inboxHidden() } }
        .onAppear(perform: refreshGaps)
        .onChange(of: workspace.snapshot) { refreshGaps() }
        .onReceive(NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange).receive(on: DispatchQueue.main)) { _ in refreshGaps() }
    }

    private func refreshGaps() {
        let machines = workspace.snapshot?.machines ?? []
        let found = (workspace.client as? any InboxFeedGapsReading)?.inboxFeedGaps(environmentIDs: machines.map(\.id)) ?? []
        let next = InboxFeedGapsSummary(gaps: found, machines: machines, threads: workspace.threads)
        if next != gaps { gaps = next }
    }

    private func retryGaps() {
        (workspace.client as? any InboxFeedGapsReading)?.reloadInboxFeed(environmentIDs: workspace.machines.map(\.id))
        Task { await workspace.refresh() }
    }

    @ViewBuilder
    private var intro: some View {
        muted(GoatL10n.sourceText("Pending questions, approvals and decisions from threads."), size: 14)
        if Self.showsHistoryButton(workspace.navigator) {
            GoatCardActionButton(GoatL10n.sourceText("Decision inbox and history")) { routes.openDecisionInbox?() }
        }
    }

    @ViewBuilder
    private func stateContent(items: [InboxDecisionItem]) -> some View {
        switch Self.content(for: workspace.loadState, items: items) {
        case .loading:
            VStack(alignment: .leading, spacing: 8) {
                muted(GoatL10n.sourceText("Loading decisions…"), size: 14)
                GoatLoadingSkeletonView(label: GoatL10n.sourceText("Loading decisions…"), rowCount: 3)
            }
        case .failed(let message):
            VStack(alignment: .leading, spacing: 12) {
                Text(GoatL10n.sourceText("Some decisions could not be loaded."))
                    .font(.system(size: 14))
                    .foregroundStyle(palette.danger.color)
                    .accessibilityAddTraits(.isStaticText)
                muted(GoatCoreErrorText.shown(message), size: 14)
                GoatCardActionButton(
                    GoatL10n.string(.actionRetry, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
                ) { Task { await workspace.refresh() } }
            }
        case .empty:
            // With gaps the list is not known to be empty.
            if gaps.isEmpty {
                GoatEmptyStateView(
                    symbolName: "checkmark.circle",
                    title: GoatL10n.sourceText("No pending thread requests"),
                    subtitle: GoatL10n.sourceText("Pending questions and approvals from connected environments will appear here."),
                    actionTitle: nil,
                    onAction: nil
                )
            }
        case .queue:
            if let focus = viewModel.focusedItem(in: items) {
                current(focus.item, position: focus.position, total: focus.total, items: items)
            }
        case .unattached:
            EmptyView()
        }
    }

    private func current(_ item: InboxDecisionItem, position: Int, total: Int, items: [InboxDecisionItem]) -> some View {
        let machines = workspace.snapshot?.machines ?? []
        let responding = viewModel.inFlightItemIDs.contains(item.id)
        return VStack(alignment: .leading, spacing: 16) {
            if item.isPaused {
                muted(InboxRequestCopy.checking(GoatL10n.activeLocale), size: 14)
            }
            muted(decisionsCountLine(isPartial: !gaps.isEmpty, queueCount: items.count), size: 14)
            Text(GoatThreadTitle.display(item.threadTitle))
                .font(.system(size: 14, weight: .bold))
                .foregroundStyle(palette.foreground.color)
            if let parent = item.parentTitle, !parent.isEmpty {
                muted(InboxRequestCopy.askedBy(parent, GoatL10n.activeLocale), size: 12)
            }
            muted(decisionsStatusLine(environment: inboxMachineKey(for: item, machines: machines).label, position: position, total: total), size: 12)
            if item.routedToParent {
                muted(
                    InboxRequestCopy.handledFirst(by: item.parentTitle, GoatL10n.activeLocale),
                    size: 14
                )
            }
            if let escalation = item.escalation {
                muted(InboxRequestCopy.handedOver(by: escalation.by, reason: escalation.reason, GoatL10n.activeLocale), size: 14)
            }
            InboxExpandedBody(
                viewModel: viewModel,
                item: item,
                queue: items,
                routes: routes,
                client: workspace.client,
                onRefresh: { await workspace.refresh() },
                onOpenThread: { openThread(item) },
                presentation: .decisions
            )
            if let error = viewModel.itemErrors[item.id] {
                Text(InboxRequestCopy.error(error, GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    .font(.system(size: 14))
                    .foregroundStyle(palette.danger.color)
            }
            HStack(spacing: 12) {
                GoatCardActionButton(GoatL10n.sourceText("Skip"), isDisabled: responding) { viewModel.advanceFocus(in: items) }
                GoatCardActionButton(GoatL10n.sourceText("Go to thread")) { openThread(item) }
            }
            // Go to thread can stop on an ambiguous machine; say why, as the Inbox tab does.
            if let error = viewModel.actionErrorMessage {
                Text(InboxRequestCopy.error(error, GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    .font(.system(size: 12))
                    .foregroundStyle(palette.danger.color)
            }
            muted(InboxRequestCopy.openForAttachments(GoatL10n.activeLocale), size: 12)
        }
        .id(item.id)
    }

    private func muted(_ text: String, size: CGFloat) -> some View {
        Text(text)
            .font(.system(size: size))
            .foregroundStyle(palette.foregroundMuted.color)
            .fixedSize(horizontal: false, vertical: true)
    }

    private func openThread(_ item: InboxDecisionItem) {
        switch viewModel.resolveThreadOpen(for: item, in: workspace.snapshot) {
        case .resolved(let threadID, let machineID):
            routes.openThread(threadID, machineID)
        }
    }
}

/// RN DecisionInboxRow (DecisionInboxRow.tsx): the waiting count with a chevron at the top of the split-view thread
/// list; hidden with nothing pending or while Decisions is not registered.
public struct DecisionInboxRow: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var workspace: WorkspaceViewModel

    public init(workspace: WorkspaceViewModel) {
        self.workspace = workspace
    }

    static func open(_ navigator: GoatNavigator) {
        guard navigator.canOpen(.decisions) else { return }
        navigator.navigate(.decisions)
    }

    public var body: some View {
        let machines = workspace.snapshot?.machines ?? []
        let items = inboxLiveItems(workspace.snapshot?.inboxItems ?? [], machines: machines)
        let waiting = inboxQueueWaitingCount(items: items)
        if workspace.navigator.canOpen(.decisions), let label = decisionInboxRowLabel(waiting: waiting, total: items.count) {
            Button {
                Self.open(workspace.navigator)
            } label: {
                HStack(spacing: 12) {
                    Text(label)
                        .font(.system(size: 14, weight: .bold))
                        .foregroundStyle(palette.foreground.color)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Image(systemName: "chevron.right")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .accessibilityHidden(true)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
                .frame(minHeight: 48)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(label)
        }
    }
}
