import SwiftUI

/// RN ThreadAgentsSheet.tsx:54-150: the live turn roster and its workflow groups.
public struct ThreadAgentsRouteScreen: View {
    @State private var model: ThreadAgentsViewModel
    private let navigator: GoatNavigator
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    @State private var selectedPhases: [String: String] = [:]
    @State private var transcript: ThreadSubagentTranscriptModel?

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var resolvedNavigationTitle: String {
        GoatL10n.sourceText("Agents", locale: effectiveLocale)
    }

    public init(ref: GoatThreadRef, client: any GoatCoreClientProtocol, navigator: GoatNavigator) {
        _model = State(initialValue: ThreadAgentsViewModel(environmentID: ref.environmentId, threadID: ref.threadId, client: client))
        self.navigator = navigator
    }

    init(model: ThreadAgentsViewModel, navigator: GoatNavigator) {
        _model = State(initialValue: model)
        self.navigator = navigator
    }

    public var body: some View {
        // RN hosts a native header in the sheet: title "Agents", an xmark that closes it (ThreadAgentsSheet.tsx:160-193).
        // Without stop permission RN hides Stop and says nothing (SubagentStopButton.tsx:23-33).
        content
        .background(palette.sheet.color)
        .presentationDragIndicator(.visible)
        .presentationCornerRadius(24)
        .navigationTitle(resolvedNavigationTitle)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            ToolbarItem(placement: closePlacement) {
                // RN tints the header with the foreground ink (tintColorClassName "accent-foreground").
                Button { navigator.goBack() } label: { Image(systemName: "xmark") }
                    .tint(palette.foreground.color)
                    .accessibilityLabel(GoatL10n.sourceText("Close agents", locale: effectiveLocale))
            }
        }
        .task(id: model.retryID) { await model.listen() }
        .sheet(item: $transcript) { ThreadSubagentTranscriptSheet(model: $0).environment(\.goatPalette, palette) }
        .alert(model.stopFailureTitle, isPresented: Binding(get: { model.stopFailure != nil }, set: { if !$0 { model.stopFailure = nil } })) {
            Button(GoatL10n.sourceText("OK", locale: effectiveLocale)) { model.stopFailure = nil }
        } message: { Text(model.stopFailure ?? "") }
    }

    private var closePlacement: ToolbarItemPlacement {
        #if os(iOS)
        .topBarTrailing
        #else
        .confirmationAction
        #endif
    }

    @ViewBuilder private var content: some View {
        switch model.state {
        case .loading:
            ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
        case .empty:
            Text(GoatL10n.sourceText("No agents in this turn.", locale: effectiveLocale))
                .font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top).padding(.top, 24)
        case .failed(let message):
            VStack(spacing: 12) {
                Text(GoatL10n.sourceText("Could not load agents", locale: effectiveLocale)).font(.headline)
                Text(message).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                Button(GoatL10n.sourceText("Retry", locale: effectiveLocale)) { model.prepareRetry() }
            }.padding(24).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        case .loaded:
            let turn = model.roster.flatMap { deriveAgentTurnRoster(runs: $0.runs, agents: $0.agents) }
            // RN ticks elapsed seconds only while an agent is live (ThreadAgentsSheet.tsx:69-71,140).
            if (turn?.liveCount ?? 0) > 0 {
                TimelineView(.periodic(from: .now, by: 1)) { timeline in roster(turn, now: timeline.date) }
            } else {
                roster(turn, now: Date())
            }
        }
    }

    private func roster(_ turn: AgentTurnRoster?, now: Date) -> some View {
        let agents = (turn?.agents ?? []).filter { $0.childKind != .subthread }
        return ScrollView {
            LazyVStack(spacing: 0) {
                ForEach(agents) { agent in
                    if let group = model.roster?.workflowGroups.first(where: { $0.workflowID == agent.id }) {
                        workflow(agent, group: group, now: now)
                    } else {
                        row(agent, now: now)
                        Rectangle().fill(palette.hairlineColor).frame(height: 0.5)
                    }
                }
            }.padding(.horizontal, 20)
        }
    }

    private func row(_ agent: AgentSnapshot, now: Date, allowStop: Bool = true, workflowOpen: (() -> Void)? = nil, workflowExpanded: Bool? = nil) -> some View {
        let resolved = model.row(for: agent, now: now)
        let stop: SubagentRowStop? = if allowStop, let target = resolved.stop, let confirmation = resolved.stopConfirmation {
            SubagentRowStop(confirmation: confirmation, stopping: model.stoppingAgentIDs.contains(agent.id)) {
                Task { await model.stop(target) }
            }
        } else { nil }
        let childOpen: (() -> Void)? = resolved.openTarget.flatMap { target in
            navigator.canOpen(.thread) ? { open(target) } : nil
        }
        let recordOpen: (() -> Void)? = agent.isReadOnlyNative && !agent.isWorkflow ? { transcript = model.transcript(for: agent) } : nil
        let ownHint = childOpen == nil && recordOpen != nil ? ThreadConversationL10n.agentOpens(effectiveLocale) : resolved.openHint
        return SubagentRowView(row: resolved.model, elapsed: resolved.elapsedLabel, metadata: resolved.metadata,
            openHint: workflowOpen == nil ? ownHint : (workflowExpanded == true ? GoatL10n.sourceText("Collapses the workflow", locale: effectiveLocale) : GoatL10n.sourceText("Opens the current phase", locale: effectiveLocale)),
            onOpen: workflowOpen ?? childOpen ?? recordOpen, stop: stop, workflowExpanded: workflowExpanded,
            details: model.roster?.rowDetailsByAgentID[agent.id], providerDriver: agent.remoteHost == nil ? agent.driver : nil)
    }

    private func workflow(_ agent: AgentSnapshot, group: ThreadAgentWorkflowGroup, now: Date) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            row(agent, now: now, workflowOpen: group.phases.isEmpty ? nil : {
                selectedPhases[group.workflowID] = nextThreadAgentPhase(group.phases, selected: selectedPhases[group.workflowID])
            }, workflowExpanded: selectedPhases[group.workflowID] != nil)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack {
                    ForEach(group.phases) { phase in
                        Button {
                            selectedPhases[group.workflowID] = nextThreadAgentPhase(group.phases, selected: selectedPhases[group.workflowID], tapped: phase.id)
                        } label: {
                            Label(threadAgentPhaseLabel(phase), systemImage: phaseSymbol(phase))
                        }
                        .buttonStyle(.plain)
                        .font(.caption)
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 10).padding(.vertical, 6)
                        .background(selectedPhases[group.workflowID] == phase.id ? palette.rowSelected.color : palette.groupedCard.color, in: Capsule())
                        .accessibilityLabel(threadAgentPhaseAccessibilityLabel(phase))
                        .accessibilityAddTraits(selectedPhases[group.workflowID] == phase.id ? .isSelected : [])
                    }
                }
            }
            if let selected = selectedPhases[group.workflowID], let phase = group.phases.first(where: { $0.id == selected }) {
                if phase.members.isEmpty { Text(GoatL10n.sourceText("No agents yet", locale: effectiveLocale)).font(.footnote).foregroundStyle(palette.foregroundMuted.color) }
                ForEach(phase.members) { member in
                    VStack(alignment: .leading, spacing: 0) {
                        row(member, now: now, allowStop: false)
                        if member.status == .failed, let raw = model.roster?.failureDetailsByAgentID[member.id], let error = subagentCardDetail(raw) {
                            // RN colors a failed member's error with the failed tone's adaptive rose, on one line
                            // (ThreadWorkflowGroup.tsx:270-274, SUBAGENT_TONE_TEXT_CLASS.failed).
                            Text(error).font(.caption).lineLimit(1)
                                .foregroundStyle(agentToneHex(.failed, dark: colorScheme == .dark)?.color ?? palette.danger.color)
                                .padding(.leading, 20)
                        }
                    }
                }
            }
        }.padding(12).background(palette.card.color, in: RoundedRectangle(cornerRadius: 12)).padding(.vertical, 8)
    }

    private func phaseSymbol(_ phase: ThreadAgentWorkflowPhase) -> String {
        if phase.members.allSatisfy({ $0.status == .pending }) { return "circle.dashed" }
        if phase.members.contains(where: { $0.status.isActive || $0.status == .idle }) { return "circle.inset.filled" }
        if phase.members.contains(where: { $0.status == .failed }) { return "xmark.circle.fill" }
        if phase.members.allSatisfy({ $0.status == .completed }) { return "checkmark.circle.fill" }
        return "circle"
    }

    private func open(_ target: AgentOpenTarget) {
        ThreadAgentsNavigation.open(target, navigator: navigator)
    }
}

enum ThreadAgentsNavigation {
    @MainActor @discardableResult
    static func open(_ target: AgentOpenTarget, navigator: GoatNavigator) -> Bool {
        // RN ThreadAgentsSheet.tsx:87-103 tries a thread inspector first on wide layouts. Shell hook: use that
        // inspector once native supports thread content; until then replace this leaf on every width.
        let route = GoatRoute.thread(.existing(GoatThreadRef(environmentId: target.environmentID, threadId: target.threadID)))
        guard navigator.registry.canDraw(route) else { return false }
        // RN plays a selection haptic before opening the child (ThreadAgentsSheet.tsx:87-88).
        GoatHaptics.shared.trigger(.selectionTick)
        navigator.goBack()
        // The linked-thread step (#6721): stay, go back to the thread below, or push (useOpenLinkedThread.ts:20-34).
        return navigator.openLinkedThread(GoatThreadRef(environmentId: target.environmentID, threadId: target.threadID))
    }
}
