import SwiftUI

/// What the line leaves out: the whole goal with its controls, Persistence mode, and each agent and task with its Stop.
struct ThreadStatusSheet: View {
    let viewModel: ThreadDetailViewModel
    let floating: ThreadFloatingControlModel
    let thread: GoatThreadRef
    let destinations: ThreadChromeDestinations
    @State private var agents: ThreadAgentsViewModel
    @State private var goalControls: ThreadGoalControls
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss

    init(viewModel: ThreadDetailViewModel, floating: ThreadFloatingControlModel, thread: GoatThreadRef, destinations: ThreadChromeDestinations) {
        self.viewModel = viewModel
        self.floating = floating
        self.thread = thread
        self.destinations = destinations
        _agents = State(initialValue: ThreadAgentsViewModel(environmentID: thread.environmentId, threadID: thread.threadId, client: viewModel.client))
        _goalControls = State(initialValue: ThreadGoalControls(viewModel: viewModel))
    }

    private var copy: ThreadStatusCopy { ThreadStatusCopy(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    if let goal = viewModel.turnControl.control.goal { goalSection(goal) }
                    if let persistence = viewModel.persistenceState { persistenceSection(persistence) }
                    agentsSection
                    if !floating.tasks.isEmpty { tasksSection }
                    // With a goal it stands below the goal's buttons.
                    if viewModel.turnControl.control.goal == nil, let error = viewModel.turnControl.actionError { errorText(error) }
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
                    Button { dismiss() } label: { Image(systemName: "xmark") }.tint(palette.foreground.color).accessibilityLabel(copy.close)
                }
            }
        }
        .presentationDetents([.medium, .large])
        .task { await agents.listen() }
        .confirmationDialog(copy.clearQuestion, isPresented: $goalControls.asksToClear, titleVisibility: .visible) {
            Button(copy.clear, role: .destructive) { Task { await goalControls.clear() } }
            Button(copy.cancel, role: .cancel) {}
        } message: {
            Text(copy.clearMessage)
        }
    }

    // MARK: Goal

    /// The objective can be pages long, so what the goal used and its buttons come before it.
    private func goalSection(_ goal: ThreadProviderGoalSnapshot) -> some View {
        section(copy.goalTitle) {
            Text(copy.state(of: goal, isWorking: viewModel.isStreamingActive)).font(.subheadline.weight(.semibold)).foregroundStyle(palette.foreground.color)
            goalUsage(goal)
            if goalControls.isAvailable { goalButtons }
            if let error = viewModel.turnControl.actionError { errorText(error) }
            Text(goal.objective)
                .font(.subheadline)
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 4)
            if let check = goal.lastCheck, !check.isEmpty {
                Text("\(copy.lastCheck): \(check)").font(.footnote).foregroundStyle(palette.foregroundMuted.color)
            }
        }
    }

    /// "Tokens 433K / 1M  Time 36m" in one line, or one below the other when large text leaves no room.
    @ViewBuilder
    private func goalUsage(_ goal: ThreadProviderGoalSnapshot) -> some View {
        let rows = ForEach(copy.usage(of: goal), id: \.label) { row in
            HStack(spacing: 4) {
                Text(row.label).foregroundStyle(palette.foregroundMuted.color)
                Text(row.value).monospacedDigit().foregroundStyle(palette.foreground.color)
            }
            .font(.footnote)
            .accessibilityElement(children: .combine)
        }
        if !copy.usage(of: goal).isEmpty {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 16) { rows }.lineLimit(1)
                VStack(alignment: .leading, spacing: 4) { rows }
            }
        }
    }

    private var goalButtons: some View {
        let buttons = Group {
            if goalControls.canPause { filledButton(copy.pause) { await viewModel.perform(.pauseGoal) } }
            if goalControls.canResume { filledButton(copy.resume) { await viewModel.perform(.resumeGoal) } }
            filledButton(copy.clear, isDanger: true) { goalControls.askToClear() }
        }
        return ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) { buttons }.lineLimit(1)
            VStack(spacing: 8) { buttons }
        }
        .disabled(viewModel.turnControl.busyAction != nil)
        .opacity(viewModel.turnControl.busyAction == nil ? 1 : 0.5)
        .padding(.vertical, 4)
    }

    private func persistenceSection(_ state: ThreadStatusLine.Persistence) -> some View {
        section(copy.persistenceTitle) {
            Text(copy.persistence(state)).font(.subheadline).foregroundStyle(palette.foreground.color)
            if viewModel.canControlPersistence {
                button(state == .paused ? copy.resume : copy.pause) {
                    await viewModel.perform(state == .paused ? .resumePersistence : .pausePersistence)
                }
                .disabled(viewModel.turnControl.busyAction != nil)
            }
        }
    }

    // MARK: Agents and tasks

    @ViewBuilder
    private var agentsSection: some View {
        let turn = agents.roster.flatMap { deriveAgentTurnRoster(runs: $0.runs, agents: $0.agents) }
        if let turn, floating.agents != nil {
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

    private func filledButton(_ title: String, isDanger: Bool = false, _ action: @escaping @MainActor () async -> Void) -> some View {
        Button { Task { await action() } } label: {
            Text(title)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(isDanger ? palette.danger.color : palette.foreground.color)
                .padding(.horizontal, 12)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color, in: Capsule())
                .contentShape(Capsule())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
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
