import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Hands `content` the running work of one thread, and again whenever it changes.
struct ThreadLiveWorkReader<Content: View>: View {
    let environmentID: String
    let threadID: String
    var store: LiveThreadWorkStore = .shared
    @ViewBuilder let content: (ThreadLiveWork) -> Content
    @State private var seen = 0

    var body: some View {
        let _ = seen
        content(store.work(environmentID: environmentID, threadID: threadID))
            .onReceive(NotificationCenter.default.publisher(for: .goatLiveThreadWorkDidChange, object: store).receive(on: DispatchQueue.main)) { note in
                let raw = ComposerRemoteThreadIDParser.parse(threadID).rawThreadID
                if note.userInfo?["threadId"] as? String == raw { seen &+= 1 }
            }
    }
}

/// One card with its choices, its Stop and the work of its agents.
struct ThreadWorkflowCardHost: View {
    @Environment(\.goatPalette) private var palette
    let run: FfiWorkflowRunView
    let viewModel: ThreadDetailViewModel
    @State private var opened: OpenedAgent?

    private struct OpenedAgent: Identifiable { let id: UInt32 }

    var body: some View {
        ThreadWorkflowCardView(
            run: run,
            choice: Binding(
                get: { viewModel.feedState.workflowChoices[run.taskId] ?? ThreadWorkflowCardChoice() },
                set: { viewModel.feedState.workflowChoices[run.taskId] = $0 }
            ),
            onStop: viewModel.stopAction(run.stopTarget),
            onOpenAgent: { opened = OpenedAgent(id: $0.index) }
        )
        .sheet(item: $opened) { agent in
            WorkflowAgentTranscriptSheet(run: run, first: agent.id) {
                viewModel.workflowTranscript($0, isWorking: run.isActive && $0.state == .running)
            }
                .environment(\.goatPalette, palette)
        }
    }
}

/// Running work that no row of the feed shows, such as a workflow that outlived its folded turn.
struct ThreadLiveWorkSection: View {
    let work: ThreadLiveWork
    /// Ids of the agents the feed draws.
    let shownIDs: Set<String>
    let viewModel: ThreadDetailViewModel
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    var body: some View {
        let items = work.unshown(shownIDs)
        if !items.isEmpty || work.hiddenCount > 0 {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(items, id: \.taskId) { item in
                    if let run = item.workflow {
                        ThreadWorkflowCardHost(run: run, viewModel: viewModel)
                    } else {
                        ThreadLiveTaskRow(task: item, onStop: viewModel.stopAction(item.stopTarget))
                    }
                }
                if work.hiddenCount > 0 {
                    Text(ThreadWorkflowCopy.otherTasks(work.hiddenCount, GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                        .goatFont(.workLog)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.leading, 12)
                        .padding(.vertical, 8)
                }
            }
            .padding(.top, 8)
        }
    }
}

/// A subagent that runs now: what it does and a way to stop it.
struct ThreadLiveTaskRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let task: FfiLiveWork
    var onStop: (() async throws -> Void)?
    @State private var isStopping = false
    @State private var stopError: String?

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let mark = ThreadWorkflowCopy.mark(task.isPending ? .queued : .running, effectiveLocale)
        let title = formatSubagentDisplayTitle(task.title ?? ThreadWorkflowCopy.subagent(effectiveLocale))
        HStack(spacing: 10) {
            Image(systemName: mark.symbol).foregroundStyle(mark.ink(palette)).frame(width: 20).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).foregroundStyle(palette.foreground.color).lineLimit(1)
                Text([mark.label, task.progress ?? task.lastToolSummary ?? task.lastToolName].compactMap { $0 }.joined(separator: " · "))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(2)
                if let stopError { Text(stopError).foregroundStyle(palette.danger.color) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            if let onStop {
                ThreadWorkflowStopButton(title: title, isStopping: $isStopping, failure: $stopError, stop: onStop)
            }
        }
        .goatFont(.workLog)
        .padding(.leading, 12)
        .padding(.trailing, 4)
        .frame(minHeight: 56)
    }
}

/// A stop the host took keeps the button off until the work is gone from the list.
struct ThreadWorkflowStopButton: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let title: String
    @Binding var isStopping: Bool
    @Binding var failure: String?
    /// Asked before the stop. Nil stops at once.
    var question: String?
    let stop: () async throws -> Void
    @State private var isAsking = false

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Button { if question == nil { perform() } else { isAsking = true } } label: {
            Image(systemName: "stop.fill")
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(isStopping ? palette.foregroundMuted.color : palette.foreground.color)
                .goatMinTouchTarget()
        }
        .buttonStyle(.plain)
        .disabled(isStopping)
        .accessibilityLabel(ThreadWorkflowCopy.stopNamed(title, effectiveLocale))
        .alert(question ?? "", isPresented: $isAsking) {
            Button(GoatL10n.sourceText("Stop", locale: effectiveLocale), role: .destructive) { perform() }
            Button(GoatL10n.sourceText("Cancel", locale: effectiveLocale), role: .cancel) {}
        } message: {
            Text(title)
        }
    }

    private func perform() {
        isStopping = true
        failure = nil
        Task {
            do { try await stop() } catch {
                isStopping = false
                failure = GoatCoreError.userFacingMessage(for: error)
            }
        }
    }
}

extension ThreadDetailViewModel {
    /// Nil when the core names no target. The host's answer says why a stop was refused.
    func stopAction(_ target: FfiNativeStopTarget?) -> (() async throws -> Void)? {
        guard let target else { return nil }
        let environmentID = resolvedComposerEnvironmentID, threadID = inlineDiffScopedThreadID
        return { [client] in
            let live = try await mobileLiveClient(client)
            guard try await live.canStopThreadAgents(environmentID: environmentID) else {
                throw GoatCoreError.rpcFailure(message: ThreadConversationL10n.agentStopUnsupported)
            }
            try await live.stopLiveWork(environmentID: environmentID, threadID: threadID, targetJSON: target.targetJson)
        }
    }

    /// The recorded work of one agent of a workflow. Nil until the engine names the agent.
    func workflowTranscript(_ agent: FfiWorkflowAgent, isWorking: Bool) -> ThreadSubagentTranscriptModel? {
        guard let agentID = agent.agentId else { return nil }
        let environmentID = resolvedComposerEnvironmentID, threadID = inlineDiffScopedThreadID
        var known: ThreadSubagentItemRef?, searchedTo: UInt64 = 0
        return ThreadSubagentTranscriptModel(title: agent.label, modelLabel: nil) { [client] in
            let live = try await mobileLiveClient(client)
            if known == nil {
                (known, searchedTo) = try await live.searchSubagentItem(
                    environmentID: environmentID, threadID: threadID, subagentID: agentID, after: searchedTo
                )
            }
            guard let item = known else {
                if isWorking { throw ThreadSubagentNotRecordedYet() }
                throw GoatCoreError.rpcFailure(message: ThreadConversationL10n.agentNoActivity(GoatL10n.activeLocale))
            }
            return try await live.loadTurnItemRawJSON(threadID: threadID, itemID: item.itemID, runID: item.runID)
        }
    }
}
