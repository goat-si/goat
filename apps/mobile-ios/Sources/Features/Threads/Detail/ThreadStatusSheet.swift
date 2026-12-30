import SwiftUI

/// What the status line knows of computer use and the live views when it opens the sheet.
struct ThreadStatusLive: Equatable {
    var computerUse: ThreadStatusLine.ComputerUse?
    var isStoppingComputer = false
    var computerError: String?
    var browserTabs = 0
    var devices = 0
}

/// What the line leaves out: computer use with Emergency Stop, the whole goal with its controls, Persistence mode, each agent and
/// task with its Stop, and the browser tabs and devices, each opening its live view.
struct ThreadStatusSheet: View {
    let viewModel: ThreadDetailViewModel
    let floating: ThreadFloatingControlModel
    let thread: GoatThreadRef
    let destinations: ThreadChromeDestinations
    let live: ThreadStatusLive
    let onEmergencyStop: () -> Void
    var onCloseBrowserTab: ((String) async throws -> Void)? = nil
    @State private var agents: ThreadAgentsViewModel
    @State private var goalControls: ThreadGoalControls
    /// The last button pressed was the one of Persistence mode, so a failure is shown there.
    @State private var pressedPersistence = false
    @State private var pendingCloseTabID: String?
    @State private var isClosingBrowserTab = false
    @State private var browserCloseError: String?
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss

    init(
        viewModel: ThreadDetailViewModel, floating: ThreadFloatingControlModel, thread: GoatThreadRef, destinations: ThreadChromeDestinations,
        live: ThreadStatusLive = .init(), onEmergencyStop: @escaping () -> Void = {},
        onCloseBrowserTab: ((String) async throws -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.floating = floating
        self.thread = thread
        self.destinations = destinations
        self.live = live
        self.onEmergencyStop = onEmergencyStop
        self.onCloseBrowserTab = onCloseBrowserTab
        _agents = State(initialValue: ThreadAgentsViewModel(environmentID: thread.environmentId, threadID: thread.threadId, client: viewModel.client))
        _goalControls = State(initialValue: ThreadGoalControls(viewModel: viewModel))
    }

    private var copy: ThreadStatusCopy { ThreadStatusCopy(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) }
    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    enum Section: Equatable { case computerUse, goal, persistence, agents, tasks, browser, devices }

    /// Every part of the line, in its order, each one tap from the sheet's top. A live view that cannot open has no row.
    nonisolated static func sections(
        hasGoal: Bool, hasPersistence: Bool, hasAgents: Bool, hasTasks: Bool, live: ThreadStatusLive, canOpenBrowser: Bool, canOpenDevices: Bool
    ) -> [Section] {
        var shown: [Section] = []
        if live.computerUse != nil { shown.append(.computerUse) }
        if hasGoal { shown.append(.goal) }
        if hasPersistence { shown.append(.persistence) }
        if hasAgents { shown.append(.agents) }
        if hasTasks { shown.append(.tasks) }
        if live.browserTabs > 0, canOpenBrowser { shown.append(.browser) }
        if live.devices > 0, canOpenDevices { shown.append(.devices) }
        return shown
    }

    private var agentTurn: AgentTurnRoster? { agents.roster.flatMap { deriveAgentTurnRoster(runs: $0.runs, agents: $0.agents) } }

    private var shownSections: [Section] {
        Self.sections(
            hasGoal: viewModel.turnControl.control.goal != nil, hasPersistence: viewModel.persistenceState != nil,
            hasAgents: agentTurn != nil && floating.agents != nil, hasTasks: !floating.tasks.isEmpty, live: live,
            canOpenBrowser: destinations.floating.openBrowserPreview != nil, canOpenDevices: destinations.floating.openDevicePreview != nil
        )
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    ForEach(shownSections, id: \.self) { sectionView($0) }
                    if let error = actionError(at: .end) { errorText(error) }
                    if let error = floating.backgroundStopFailure { errorText("\(copy.stopFailed): \(error)") }
                    if let error = agents.stopFailure { errorText("\(copy.stopFailed): \(error)") }
                }
                .padding(20)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .background(palette.sheet.color)
            .navigationTitle(copy.title)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button { dismiss() } label: { Image(systemName: "chevron.down").font(.body.weight(.semibold)) }
                        .tint(palette.foreground.color)
                        .accessibilityLabel(copy.close)
                }
            }
        }
        .presentationDetents([.medium, .large])
        .task { await agents.listen() }
        .confirmationDialog(copy.clearQuestion, isPresented: $goalControls.asksToClear, titleVisibility: .visible) {
            Button(copy.clear, role: .destructive) {
                pressedPersistence = false
                Task { await goalControls.clear() }
            }
            Button(copy.cancel, role: .cancel) {}
        } message: {
            Text(copy.clearMessage)
        }
        .confirmationDialog(
            RemoteBrowserL10n.closeTabConfirmTitle(locale: effectiveLocale),
            isPresented: Binding(get: { pendingCloseTabID != nil }, set: { if !$0 { pendingCloseTabID = nil } }),
            titleVisibility: .visible
        ) {
            Button(RemoteBrowserL10n.closeTabTitle(locale: effectiveLocale), role: .destructive) {
                if let tabID = pendingCloseTabID {
                    pendingCloseTabID = nil
                    Task { await closeBrowserTab(tabID) }
                }
            }
            .disabled(isClosingBrowserTab)
            Button(copy.cancel, role: .cancel) { pendingCloseTabID = nil }
        } message: {
            Text(RemoteBrowserL10n.closeTabConfirmMessage(machineName: nil, locale: effectiveLocale))
        }
    }

    @ViewBuilder
    private func sectionView(_ shown: Section) -> some View {
        switch shown {
        case .computerUse: computerSection
        case .goal: if let goal = viewModel.turnControl.control.goal { goalSection(goal) }
        case .persistence: if let persistence = viewModel.persistenceState { persistenceSection(persistence) }
        case .agents: agentsSection
        case .tasks: tasksSection
        case .browser:
            browserSection
        case .devices:
            liveRow(
                GoatL10n.sourceText("Devices", locale: effectiveLocale), symbol: "iphone", text: copy.devices(live.devices),
                hint: GoatL10n.sourceText("Watch and control devices open in this thread", locale: effectiveLocale),
                open: destinations.floating.openDevicePreview
            )
        }
    }

    // MARK: Computer use and live views

    @ViewBuilder
    private var computerSection: some View {
        section(GoatL10n.sourceText("Computer use", locale: effectiveLocale)) {
            switch live.computerUse {
            case .active(let target):
                HStack(spacing: 12) {
                    Image(systemName: "desktopcomputer").font(.system(size: 14)).foregroundStyle(palette.foreground.color).accessibilityHidden(true)
                    Text(ThreadComputerUseL10n.controlling(target, effectiveLocale)).font(.subheadline).foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 0)
                    Button(action: onEmergencyStop) {
                        HStack(spacing: 6) {
                            if live.isStoppingComputer { ProgressView().controlSize(.small) } else { Image(systemName: "stop.fill").font(.system(size: 11)) }
                            Text(live.isStoppingComputer ? ThreadComputerUseL10n.stopping(effectiveLocale) : ThreadComputerUseL10n.emergencyStop(effectiveLocale))
                        }
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(palette.danger.color)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(live.isStoppingComputer)
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            case .stopped:
                HStack(spacing: 12) {
                    Image(systemName: "slash.circle").font(.system(size: 14)).foregroundStyle(palette.foregroundMuted.color).accessibilityHidden(true)
                    Text(ThreadComputerUseL10n.stopped(effectiveLocale)).font(.subheadline).foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 0)
                    note(ThreadComputerUseL10n.resumeOnDesktop(effectiveLocale))
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            case nil: EmptyView()
            }
            if let error = live.computerError { errorText(error) }
        }
    }

    @ViewBuilder
    private var browserSection: some View {
        let tabs = floating.browserTabs
        let dismissalKey = RemoteBrowserFloatDismissals.key(thread)
        let hasHidden = RemoteBrowserFloatDismissals.shared.hasHiddenTabs(in: dismissalKey, activeTabIds: tabs.map(\.id))
        section(GoatL10n.sourceText("Browser", locale: effectiveLocale)) {
            if tabs.isEmpty {
                Button {
                    dismiss()
                    destinations.floating.openBrowserPreview?(thread.environmentId)
                } label: {
                    HStack(spacing: 12) {
                        Image(systemName: "globe").font(.system(size: 14)).foregroundStyle(palette.foregroundMuted.color).accessibilityHidden(true)
                        Text(copy.tabs(live.browserTabs)).font(.subheadline).foregroundStyle(palette.foreground.color)
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(palette.foregroundMuted.color)
                            .accessibilityHidden(true)
                    }
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            } else {
                ForEach(Array(tabs.enumerated()), id: \.element.id) { index, tab in
                    let tabName = String(format: RemoteBrowserL10n.string(.tabLabel, locale: effectiveLocale), Int64(index + 1))
                    HStack(spacing: 12) {
                        Button {
                            dismiss()
                            destinations.floating.openBrowserPreview?(thread.environmentId)
                        } label: {
                            HStack(spacing: 10) {
                                Image(systemName: "globe").font(.system(size: 14)).foregroundStyle(palette.foregroundMuted.color).accessibilityHidden(true)
                                Text(tabName).font(.subheadline.weight(.medium)).foregroundStyle(palette.foreground.color).lineLimit(1)
                                Spacer(minLength: 0)
                            }
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        if onCloseBrowserTab != nil {
                            Button(role: .destructive) {
                                pendingCloseTabID = tab.id
                            } label: {
                                Text(RemoteBrowserL10n.closeTabTitle(locale: effectiveLocale))
                                    .font(.system(size: 13, weight: .semibold))
                                    .foregroundStyle(palette.danger.color)
                                    .padding(.horizontal, 10)
                                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                    .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                            }
                            .buttonStyle(.plain)
                            .disabled(isClosingBrowserTab)
                            .accessibilityLabel(RemoteBrowserL10n.closeNamedTabLabel(tabName, locale: effectiveLocale))
                        }
                    }
                }
            }
            if hasHidden {
                Button {
                    RemoteBrowserFloatDismissals.shared.unhideAll(in: dismissalKey)
                    dismiss()
                } label: {
                    Label(RemoteBrowserL10n.showPreviewLabel(locale: effectiveLocale), systemImage: "eye")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 12)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("thread-status-show-browser-preview")
            }
            if let browserCloseError { errorText(browserCloseError) }
        }
    }

    private func closeBrowserTab(_ tabID: String) async {
        guard let onCloseBrowserTab, !isClosingBrowserTab else { return }
        isClosingBrowserTab = true
        browserCloseError = nil
        defer { isClosingBrowserTab = false }
        do {
            try await onCloseBrowserTab(tabID)
        } catch {
            browserCloseError = RemoteBrowserL10n.closeTabFailed(error: error, locale: effectiveLocale)
        }
    }

    /// One row that opens the live view on the thread's machine.
    private func liveRow(_ title: String, symbol: String, text: String, hint: String, open: ((String) -> Void)?) -> some View {
        section(title) {
            Button {
                dismiss()
                open?(thread.environmentId)
            } label: {
                HStack(spacing: 12) {
                    Image(systemName: symbol).font(.system(size: 14)).foregroundStyle(palette.foregroundMuted.color).accessibilityHidden(true)
                    Text(text).font(.subheadline).foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 0)
                    Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(palette.foregroundMuted.color)
                        .accessibilityHidden(true)
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint(hint)
        }
    }

    // MARK: Goal

    enum ErrorPlace { case goal, persistence, end }

    /// Below the button that failed, and at the end when its section is gone.
    nonisolated static func errorPlace(hasGoal: Bool, hasPersistence: Bool, pressedPersistence: Bool) -> ErrorPlace {
        if hasPersistence, pressedPersistence { return .persistence }
        return hasGoal ? .goal : .end
    }

    private func actionError(at place: ErrorPlace) -> String? {
        let shown = Self.errorPlace(
            hasGoal: viewModel.turnControl.control.goal != nil, hasPersistence: viewModel.persistenceState != nil, pressedPersistence: pressedPersistence
        )
        return shown == place ? viewModel.turnControl.actionError : nil
    }

    private func goalSection(_ goal: ThreadProviderGoalSnapshot) -> some View {
        section(copy.goalTitle) {
            ThreadStatusGoalSection(goal: goal, viewModel: viewModel, controls: goalControls, error: actionError(at: .goal)) { pressedPersistence = false }
        }
    }

    private func persistenceSection(_ state: ThreadStatusLine.Persistence) -> some View {
        section(copy.persistenceTitle) {
            Text(copy.persistence(state)).font(.subheadline).foregroundStyle(palette.foreground.color)
            if viewModel.canControlPersistence {
                button(state == .paused ? copy.resume : copy.pause) {
                    pressedPersistence = true
                    await viewModel.perform(state == .paused ? .resumePersistence : .pausePersistence)
                }
                .disabled(viewModel.turnControl.busyAction != nil)
            }
            if let error = actionError(at: .persistence) { errorText(error) }
        }
    }

    // MARK: Agents and tasks

    @ViewBuilder
    private var agentsSection: some View {
        if let turn = agentTurn, floating.agents != nil {
            section(copy.agentsTitle, showAll: destinations.floating.openAgents) {
                TimelineView(.periodic(from: .now, by: turn.liveCount > 0 ? 1 : 3_600)) { clock in
                    VStack(spacing: 0) {
                        ForEach(turn.agents) { agent in
                            agentRow(agent, now: clock.date)
                            Rectangle().fill(palette.hairlineColor).frame(height: 0.5)
                        }
                    }
                }
            }
        }
    }

    private func agentRow(_ agent: AgentSnapshot, now: Date) -> some View {
        let row = agents.row(for: agent, now: now)
        let stop: SubagentRowStop? = if let target = row.stop, let confirmation = row.stopConfirmation {
            SubagentRowStop(confirmation: confirmation, stopping: agents.stoppingAgentIDs.contains(agent.id)) { Task { await agents.stop(target) } }
        } else { nil }
        let open: (() -> Void)? = row.openTarget.flatMap { target in
            destinations.openThread.map { show in { dismiss(); show(target.threadID, target.environmentID) } }
        }
        return SubagentRowView(
            row: row.model, elapsed: row.elapsedLabel, metadata: row.metadata, openHint: row.openHint, onOpen: open, stop: stop,
            details: agents.roster?.rowDetailsByAgentID[agent.id], providerDriver: agent.remoteHost == nil ? agent.driver : nil
        )
    }

    private var canStopTasks: Bool { floating.canStopTasks && !viewModel.turnRunsOrStarts }

    private var tasksSection: some View {
        let isStopping = floating.isStopping(thread: thread)
        return section(copy.tasksTitle, showAll: destinations.floating.openBackgroundWork) {
            ForEach(floating.tasks.map(BackgroundWorkRow.init)) { row in
                HStack(spacing: 12) {
                    Image(systemName: row.symbol).font(.system(size: 14)).foregroundStyle(palette.foregroundMuted.color).accessibilityHidden(true)
                    Text(row.item.label).font(.subheadline).foregroundStyle(palette.foreground.color).lineLimit(2)
                    Spacer(minLength: 0)
                    // The host has one stop for all tasks of a thread, so several share the button below.
                    if canStopTasks, floating.tasks.count == 1 { stopTasks(isStopping) }
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            }
            if canStopTasks, floating.tasks.count > 1 { stopTasks(isStopping) }
            if floating.tasksBelongToTurn {
                note(copy.endsWithTurn)
            } else if canStopTasks, floating.agentsRun, floating.backgroundWork?.delegatesChildStopToParent == true {
                note(copy.stopsAgentsToo)
            }
        }
    }

    private func stopTasks(_ isStopping: Bool) -> some View {
        button(isStopping ? copy.stopping : (floating.tasks.count > 1 ? copy.stopTasks : copy.stop)) {
            await floating.stopTasks(thread: thread, client: viewModel.client, turnRuns: viewModel.turnRunsOrStarts)
        }
        .disabled(isStopping)
        .accessibilityLabel(copy.stopTasks)
    }

    // MARK: Parts

    private func section(
        _ title: String, showAll: ((String) -> Void)? = nil, @ViewBuilder content: () -> some View
    ) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(title).font(.footnote.weight(.semibold)).foregroundStyle(palette.foregroundMuted.color).accessibilityAddTraits(.isHeader)
                Spacer()
                if let showAll { button(copy.showAll) { dismiss(); showAll(thread.environmentId) }.accessibilityLabel("\(copy.showAll), \(title)") }
            }
            content()
        }
    }

    private func button(_ title: String, isDanger: Bool = false, _ action: @escaping @MainActor () async -> Void) -> some View {
        Button { Task { await action() } } label: {
            Text(title)
                .font(.footnote.weight(.semibold))
                .foregroundStyle(isDanger ? palette.danger.color : palette.foreground.color)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private func note(_ text: String) -> some View { Text(text).font(.footnote).foregroundStyle(palette.foregroundMuted.color) }

    private func errorText(_ text: String) -> some View { Text(text).font(.footnote).foregroundStyle(palette.danger.color) }
}

/// What the goal's buttons do. Clear cannot be undone, so it asks first (audit P4-2).
@MainActor
@Observable
final class ThreadGoalControls {
    private let viewModel: ThreadDetailViewModel
    var asksToClear = false

    init(viewModel: ThreadDetailViewModel) { self.viewModel = viewModel }

    private var goal: ThreadProviderGoalSnapshot? { viewModel.turnControl.control.goal }

    var isAvailable: Bool { goal != nil && viewModel.canUseThreadOpsControl && !viewModel.isMachineOffline }
    var canPause: Bool { goal?.status == "active" }
    var canResume: Bool { goal.map { $0.status != "active" && $0.status != "complete" } == true && !viewModel.isStreamingActive }

    func askToClear() { asksToClear = true }

    func clear() async {
        asksToClear = false
        await viewModel.perform(.clearGoal)
    }
}
