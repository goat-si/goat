import SwiftUI

/// The line: a tap opens the sheet, Stop is a second button.
struct ThreadStatusLineView: View {
    static let height: CGFloat = 44
    static let bottomGap: CGFloat = 8

    let line: ThreadStatusLine
    let onOpen: () -> Void
    let onStop: () -> Void
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let copy = ThreadStatusCopy(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        HStack(spacing: 0) {
            Button(action: onOpen) {
                HStack(spacing: 8) {
                    Image(systemName: line.symbol.rawValue)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(line.symbol == .attention ? palette.foreground.color : palette.foregroundMuted.color)
                        .accessibilityHidden(true)
                    words.frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(.leading, 14)
                .padding(.vertical, typeSize.isAccessibilitySize ? 8 : 0)
                .frame(minHeight: Self.height)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(line.text())
            .accessibilityHint(copy.opens)
            if let stop = line.stop {
                Button(action: onStop) {
                    Group {
                        // The word would leave no room for the agents. VoiceOver reads it either way.
                        if typeSize.isAccessibilitySize {
                            Image(systemName: "stop.fill").opacity(line.isStopping ? 0.4 : 1)
                        } else {
                            Text(line.isStopping ? copy.stopping : copy.stop).lineLimit(1).fixedSize()
                        }
                    }
                        .font(.caption.weight(.semibold))
                        .padding(.horizontal, 10)
                        .frame(minWidth: Self.height, minHeight: Self.height)
                }
                .buttonStyle(AgentCapsuleStopButtonStyle())
                .disabled(line.isStopping)
                .accessibilityLabel(line.isStopping ? copy.stopping : copy.stopLabel(stop))
            }
            Button(action: onOpen) {
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.trailing, 14)
                    .frame(minHeight: Self.height)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHidden(true)
        }
        // The sheet has it all at every size. Larger than this, two lines cannot hold the state and the agents.
        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
        .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(ThreadRNFeedStyle.cardAlt(for: palette).color))
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        .padding(.horizontal, 16)
        .padding(.bottom, Self.bottomGap)
        .threadFeedTapExcluded()
    }

    /// The most that fits. The last form is cut at its end.
    @ViewBuilder
    private var words: some View {
        if typeSize.isAccessibilitySize {
            label(ThreadStatusLine.steps).lineLimit(2).minimumScaleFactor(0.75).fixedSize(horizontal: false, vertical: true)
        } else {
            ViewThatFits(in: .horizontal) {
                ForEach(0...ThreadStatusLine.steps, id: \.self) { label($0).lineLimit(1) }
            }
        }
    }

    private func label(_ step: Int) -> some View {
        Text(line.text(step: step))
            .font(.caption.weight(.medium))
            .monospacedDigit()
            .foregroundStyle(palette.foreground.color)
            .multilineTextAlignment(.leading)
    }
}

/// Puts the line above the composer and opens its sheet. An open request takes its room, as it did for the background status.
struct ThreadStatusLineMount: View {
    let viewModel: ThreadDetailViewModel
    let floating: ThreadFloatingControlModel
    let thread: GoatThreadRef
    let isDraft: Bool
    let destinations: ThreadChromeDestinations
    @Environment(\.locale) private var locale
    @State private var showsSheet = false

    var body: some View {
        let facts = Self.facts(viewModel: viewModel, floating: floating, thread: thread, isDraft: isDraft)
        let line = facts.flatMap { ThreadStatusLine.resolve($0, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) }
        let goal = viewModel.turnControl.control.goal
        VStack(spacing: 0) {
            if let line {
                ThreadStatusLineView(line: line, onOpen: open) { Task { await stop(line.stop) } }
            }
        }
        .onChange(of: goal, initial: true) { _, goal in
            ThreadFinishedGoals.shared.note(goal, thread: thread.threadId, lastMessage: Self.lastMessage(of: viewModel))
        }
        .sheet(isPresented: $showsSheet) {
            ThreadStatusSheet(viewModel: viewModel, floating: floating, thread: thread, destinations: destinations)
        }
    }

    private func open() {
        viewModel.requestKeyboardDismissal()
        showsSheet = true
    }

    private func stop(_ stop: ThreadStatusLine.Stop?) async {
        switch stop {
        case .agents: await floating.stopAgents(thread: thread, client: viewModel.client)
        case .tasks: await floating.stopTasks(thread: thread, client: viewModel.client, turnRuns: viewModel.turnRunsOrStarts)
        case .choose: open()
        case nil: break
        }
    }

    static func lastMessage(of viewModel: ThreadDetailViewModel) -> String? {
        viewModel.messages.last { $0.role == .user }.map { $0.sentRowID ?? $0.id }
    }

    static func facts(
        viewModel: ThreadDetailViewModel, floating: ThreadFloatingControlModel, thread: GoatThreadRef, isDraft: Bool
    ) -> ThreadStatusLine.Facts? {
        guard !isDraft, case .loaded = viewModel.loadState, !viewModel.turnControl.control.isProviderSubagent,
              ThreadPendingRequests.approvals(in: viewModel.messages).isEmpty, ThreadPendingRequests.questions(in: viewModel.messages).isEmpty
        else { return nil }
        var facts = ThreadStatusLine.Facts()
        facts.goal = viewModel.turnControl.control.goal
        facts.isWorking = viewModel.isStreamingActive
        facts.showsFinishedGoal = ThreadFinishedGoals.shared.shows(facts.goal, thread: thread.threadId, lastMessage: lastMessage(of: viewModel))
        if floating.agents != nil, let turn = floating.agentTurn {
            facts.agents = .init(live: turn.liveCount, total: turn.liveCount > 0 ? turn.agents.count : turn.settledCount)
        }
        facts.tasks = floating.tasks.map { .init(label: $0.label, isWatch: $0.taskID.hasPrefix("pull-request-watch:")) }
        facts.persistence = viewModel.persistenceState
        facts.stop = viewModel.isMachineOffline || (floating.statusStop == .tasks && viewModel.turnRunsOrStarts) ? nil : floating.statusStop
        facts.isStopping = floating.isStopping(thread: thread)
        return facts
    }
}

extension ThreadDetailViewModel {
    /// A turn runs, or a message that starts one is on its way.
    var turnRunsOrStarts: Bool {
        guard case .loaded(let detail) = loadState else { return true }
        return isSending || detail.feed?.latestRun?.status == .running
    }

    /// Persistence mode, unless an active goal has its own controls (`ThreadStatusSheet`).
    var persistenceState: ThreadStatusLine.Persistence? {
        guard isPersistenceOn, turnControl.control.goal?.status != "active" else { return nil }
        if turnControl.control.persistencePausedRunID != nil, !isStreamingActive { return .paused }
        return isStreamingActive && activeRunIDForStop != nil ? .running : nil
    }

    var canControlPersistence: Bool {
        canUseThreadOpsControl && !isMachineOffline && activeRunStopState == nil && !hasOpenApproval && !hasOpenUserInputRequest
    }
}
