import SwiftUI

/// Pure availability rule separating starting a new side chat (allowed on online remote threads when host supports it)
/// from managing local side-chat archive/delete actions.
enum ThreadSideChatAvailability {
    static func canStart(
        isMachineOffline: Bool,
        canOperateThread: Bool,
        isRemoteThread: Bool,
        hasStartDestination: Bool
    ) -> Bool {
        _ = isRemoteThread
        return !isMachineOffline && canOperateThread && hasStartDestination
    }
}

/// The line: a tap opens the sheet, Stop is a second button.
struct ThreadStatusLineView: View {
    static let height: CGFloat = 44
    static let bottomGap: CGFloat = 8

    /// Nil when the thread has only side chats to show.
    let line: ThreadStatusLine?
    /// Why Emergency Stop failed, under the line.
    var note: String? = nil
    let onOpen: () -> Void
    let onStop: () -> Void
    var sideChats = ThreadSideChats()
    var onOpenSideChats: () -> Void = {}
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let copy = ThreadStatusCopy(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        VStack(alignment: .leading, spacing: 0) {
            if let line {
                row(line, copy)
            } else {
                ThreadSideChatsSegment(chats: sideChats, isAlone: true, onOpen: onOpenSideChats)
            }
            if let note {
                Text(note)
                    .font(.caption)
                    .foregroundStyle(palette.danger.color)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 14)
                    .padding(.bottom, 8)
            }
        }
        // The sheet has it all at every size. Larger than this, two lines cannot hold the state and the agents.
        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
        .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(ThreadRNFeedStyle.cardAlt(for: palette).color))
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        .padding(.horizontal, 16)
        .padding(.bottom, Self.bottomGap)
        .threadFeedTapExcluded()
    }

    private func row(_ line: ThreadStatusLine, _ copy: ThreadStatusCopy) -> some View {
        HStack(spacing: 0) {
            Button(action: onOpen) {
                HStack(spacing: 8) {
                    Image(systemName: line.symbol.rawValue)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(line.symbol == .attention || line.symbol == .computer ? palette.foreground.color : palette.foregroundMuted.color)
                        .accessibilityHidden(true)
                    words(line).frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(.leading, 14)
                .padding(.vertical, typeSize.isAccessibilitySize ? 8 : 0)
                .frame(minHeight: Self.height)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(line.text())
            .accessibilityHint(copy.opens)
            // With the largest text Emergency Stop needs the room. The menu still opens the side chat.
            if !sideChats.threads.isEmpty, !(typeSize.isAccessibilitySize && line.stop == .computerUse) { ThreadSideChatsSegment(chats: sideChats, isAlone: false, onOpen: onOpenSideChats) }
            if line.stop == .computerUse {
                emergencyStop(line)
            } else if let stop = line.stop {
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
    }

    /// One tap, always in the danger ink, never behind the sheet.
    private func emergencyStop(_ line: ThreadStatusLine) -> some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        return Button(action: onStop) {
            HStack(spacing: 6) {
                if line.isStopping {
                    ProgressView().controlSize(.small)
                } else {
                    Image(systemName: "stop.fill").font(.system(size: 11)).accessibilityHidden(true)
                }
                if !typeSize.isAccessibilitySize {
                    Text(line.isStopping ? ThreadComputerUseL10n.stopping(locale) : ThreadComputerUseL10n.emergencyStop(locale))
                        .lineLimit(1)
                        .fixedSize()
                }
            }
            .font(.caption.weight(.semibold))
            .foregroundStyle(palette.danger.color)
            .padding(.horizontal, 10)
            .frame(minWidth: Self.height, minHeight: Self.height)
            .contentShape([.interaction, .accessibility], Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(line.isStopping)
        .accessibilityLabel(line.isStopping ? ThreadComputerUseL10n.stopping(locale) : ThreadComputerUseL10n.emergencyStop(locale))
    }

    /// The most that fits. The last form is cut at its end.
    @ViewBuilder
    private func words(_ line: ThreadStatusLine) -> some View {
        if typeSize.isAccessibilitySize {
            label(line, ThreadStatusLine.steps).lineLimit(2).minimumScaleFactor(0.75).fixedSize(horizontal: false, vertical: true)
        } else {
            ViewThatFits(in: .horizontal) {
                ForEach(0...ThreadStatusLine.steps, id: \.self) { label(line, $0).lineLimit(1) }
            }
        }
    }

    private func label(_ line: ThreadStatusLine, _ step: Int) -> some View {
        Text(line.text(step: step))
            .font(.caption.weight(.medium))
            .monospacedDigit()
            .foregroundStyle(palette.foreground.color)
            .multilineTextAlignment(.leading)
    }
}

/// Puts the line above the composer and opens its sheet. It stays beside an open approval or question, so their Stops do too.
/// While the thread loads, is a draft or is a provider's sub-agent, only computer use with its Emergency Stop and the live views
/// the band showed then (`ThreadFloatingControlLogic.state`: a draft keeps its devices, never tabs) are on it.
struct ThreadStatusLineMount: View {
    let viewModel: ThreadDetailViewModel
    let floating: ThreadFloatingControlModel
    let thread: GoatThreadRef
    let isDraft: Bool
    let destinations: ThreadChromeDestinations
    var liveSurfaces: LiveSurfaceClients = .current
    var externalSideChatsPresented: Binding<Bool>? = nil
    @Environment(\.locale) private var locale
    @State private var showsSheet = false
    @State private var showsSideChats = false
    @State private var computer = ThreadComputerUseStopModel()

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    private var sideChatsPresented: Binding<Bool> {
        Binding(
            get: { showsSideChats || (externalSideChatsPresented?.wrappedValue == true) },
            set: { next in
                showsSideChats = next
                externalSideChatsPresented?.wrappedValue = next
            }
        )
    }

    private var canOperateThread: Bool {
        !viewModel.isMachineOffline
            && floating.backgroundWork?.canOperateThread != false
            && !ThreadFloatingControlLogic.isRemoteMachineThread(thread.threadId)
            && !ThreadFloatingControlLogic.isRemoteMachineThread(HostScopedThreadID.rawThreadID(from: thread.threadId))
    }

    private var canStartSideChat: Bool {
        ThreadSideChatAvailability.canStart(
            isMachineOffline: viewModel.isMachineOffline,
            canOperateThread: floating.backgroundWork?.canOperateThread != false,
            isRemoteThread: ThreadFloatingControlLogic.isRemoteMachineThread(thread.threadId)
                || ThreadFloatingControlLogic.isRemoteMachineThread(HostScopedThreadID.rawThreadID(from: thread.threadId)),
            hasStartDestination: destinations.newSideChat != nil
        )
    }

    private var canManageSideChats: Bool {
        canOperateThread
    }

    var body: some View {
        let probe = ThreadComputerUseProbe(viewModel: viewModel)
        let computerState = probe.state
        let computerUse = computer.status(activity: probe.activity, state: computerState)
        let facts = Self.facts(
            viewModel: viewModel, floating: floating, thread: thread, isDraft: isDraft, entries: destinations.floating,
            computerUse: computerUse, isStoppingComputer: computer.isStopping
        )
        let line = facts.flatMap { ThreadStatusLine.resolve($0, locale: effectiveLocale) }
        let goal = viewModel.turnControl.control.goal
        let sideChats = isDraft ? ThreadSideChats() : floating.sideChats
        VStack(spacing: 0) {
            if line != nil || !sideChats.threads.isEmpty {
                ThreadStatusLineView(
                    line: line, note: computerUse == nil ? nil : computer.errorMessage, onOpen: open,
                    onStop: { Task { await stop(line?.stop) } }, sideChats: sideChats, onOpenSideChats: { openSideChats(sideChats) }
                )
            }
        }
        .sheet(isPresented: sideChatsPresented) {
            ThreadSideChatsSheet(
                chats: floating.sideChats,
                onOpen: openSideChat,
                onStart: canStartSideChat ? destinations.newSideChat : nil,
                canManage: canManageSideChats,
                onArchive: { chat in
                    _ = try await viewModel.client.setThreadArchived(threadID: chat.id, isArchived: true)
                },
                onUnarchive: { chat in
                    _ = try await viewModel.client.setThreadArchived(threadID: chat.id, isArchived: false)
                },
                onDelete: { chat in
                    try await viewModel.client.deleteThread(threadID: chat.id)
                }
            )
        }
        .onChange(of: goal, initial: true) { _, goal in
            ThreadFinishedGoals.shared.note(goal, thread: thread.threadId, lastMessage: Self.lastMessage(of: viewModel))
        }
        .onChange(of: computerState.hostStopped, initial: true) { _, stopped in computer.observe(hostStopped: stopped) }
        .onChange(of: probe.isRunning) { _, running in if !running { computer.forget() } }
        .onChange(of: viewModel.threadID) { _, _ in computer.forget() }
        .sheet(isPresented: $showsSheet) {
            let scopedBrowser = liveSurfaces.scoped(to: thread.environmentId).browser
            ThreadStatusSheet(
                viewModel: viewModel, floating: floating, thread: thread, destinations: destinations,
                live: .init(
                    computerUse: computerUse, isStoppingComputer: computer.isStopping, computerError: computer.errorMessage,
                    browserTabs: facts?.browserTabs ?? 0, devices: facts?.devices ?? 0
                ),
                onEmergencyStop: { Task { await probe.stop(computer, locale: effectiveLocale) } },
                onCloseBrowserTab: canOperateThread ? scopedBrowser.map { browser in
                    { tabID in try await browser.closeTab(threadId: thread.threadId, tabId: tabID) }
                } : nil
            )
        }
    }

    private func open() {
        viewModel.requestKeyboardDismissal()
        showsSheet = true
    }

    /// Opens the single side chat directly when there are no archived side chats; otherwise opens the sheet
    /// so archived side chats and swipe/menu management remain reachable (`P1-2`).
    private func openSideChats(_ chats: ThreadSideChats) {
        viewModel.requestKeyboardDismissal()
        if chats.threads.count == 1, chats.archivedThreads.isEmpty, let only = chats.threads.first {
            openSideChat(only)
        } else {
            showsSideChats = true
        }
    }

    private func openSideChat(_ chat: ThreadSummary) {
        viewModel.client.noteOpenedSideChat(chat)
        destinations.openThread?(chat.id, chat.machineID.isEmpty ? thread.environmentId : chat.machineID)
    }

    private func stop(_ stop: ThreadStatusLine.Stop?) async {
        switch stop {
        case .agents: await floating.stopAgents(thread: thread, client: viewModel.client)
        case .tasks: await floating.stopTasks(thread: thread, client: viewModel.client, turnRuns: viewModel.turnRunsOrStarts)
        case .choose: open()
        case .computerUse: await ThreadComputerUseProbe(viewModel: viewModel).stop(computer, locale: effectiveLocale)
        case nil: break
        }
    }

    static func lastMessage(of viewModel: ThreadDetailViewModel) -> String? {
        viewModel.messages.last { $0.role == .user }.map { $0.sentRowID ?? $0.id }
    }

    static func facts(
        viewModel: ThreadDetailViewModel, floating: ThreadFloatingControlModel, thread: GoatThreadRef, isDraft: Bool,
        entries: ThreadFloatingControlDestinations = .init(), computerUse: ThreadStatusLine.ComputerUse? = nil, isStoppingComputer: Bool = false
    ) -> ThreadStatusLine.Facts? {
        var facts = ThreadStatusLine.Facts()
        facts.computerUse = computerUse
        facts.isStoppingComputer = isStoppingComputer
        let surfaces = ThreadFloatingControlLogic.state(ThreadFloatingControlInput(floating: floating, entries: entries, isDraft: isDraft))
        facts.browserTabs = surfaces.browserTabCount
        facts.devices = surfaces.devicePreviewCount
        guard !isDraft, case .loaded = viewModel.loadState, !viewModel.turnControl.control.isProviderSubagent
        else { return computerUse == nil && facts.browserTabs == 0 && facts.devices == 0 ? nil : facts }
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
