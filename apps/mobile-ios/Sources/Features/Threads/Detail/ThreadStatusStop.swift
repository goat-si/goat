import Foundation

/// What runs beside the turn and what can end it. A stop here never ends the running turn, also where the host would stop the
/// thread's children with it (audit P4-1).
extension ThreadFloatingControlModel {
    var agentTurn: AgentTurnRoster? { roster.flatMap { deriveAgentTurnRoster(runs: $0.runs, agents: $0.agents) } }

    var liveAgents: [AgentSnapshot] { (agentTurn?.agents ?? []).filter(\.status.isActive) }

    /// Background work that is no agent.
    var tasks: [ThreadBackgroundWork.Item] { (backgroundWork?.items ?? []).filter { $0.kind != .subagent } }

    private var agentItems: [ThreadBackgroundWork.Item] { (backgroundWork?.items ?? []).filter { $0.kind == .subagent } }

    var agentsRun: Bool { !liveAgents.isEmpty || !agentItems.isEmpty }

    /// The turn holds its tasks, and only its own Stop ends them.
    var tasksBelongToTurn: Bool { backgroundWork?.parentBusy ?? false }

    var canStopTasks: Bool { !tasks.isEmpty && !tasksBelongToTurn && backgroundWork?.canOperateThread == true }

    var agentStopTargets: [AgentStopTarget] { canStopAgents ? liveAgents.compactMap(resolveAgentStopTarget) : [] }

    /// Agents the roster cannot stop by name, by their own threads.
    private var agentThreadsToStop: [String] {
        guard backgroundWork?.canOperateThread == true else { return [] }
        let named = canStopAgents ? Set(liveAgents.filter { resolveAgentStopTarget($0) != nil }.compactMap(\.childThreadID)) : []
        var seen = named
        return agentItems.compactMap(\.childThreadID).filter { seen.insert($0).inserted }
    }

    var canStopRunningAgents: Bool { !agentStopTargets.isEmpty || !agentThreadsToStop.isEmpty }

    var statusStop: ThreadStatusLine.Stop? {
        if agentsRun, !tasks.isEmpty { return canStopRunningAgents || canStopTasks ? .choose : nil }
        if agentsRun { return canStopRunningAgents ? .agents : nil }
        return canStopTasks ? .tasks : nil
    }

    func isStopping(thread: GoatThreadRef, now: Date = Date()) -> Bool {
        let running = Set((backgroundWork?.items ?? []).map(\.taskID) + liveAgents.map(\.id))
        return stopStore.request(for: thread)?.isPending(running: running, now: now) ?? false
    }

    /// Ends every running agent and nothing else.
    func stopAgents(thread: GoatThreadRef, client: any GoatCoreClientProtocol) async {
        let targets = agentStopTargets, threads = agentThreadsToStop, environment = thread.environmentId
        guard !targets.isEmpty || !threads.isEmpty else { return }
        await stop(thread: thread, ids: liveAgents.map(\.id) + agentItems.map(\.taskID)) {
            await withTaskGroup(of: String?.self) { group in
                for target in targets { group.addTask { await Self.failure { try await client.stopThreadAgent(environmentID: environment, target: target) } } }
                for id in threads { group.addTask { await Self.failure { try await client.interruptThreadTurn(environmentID: environment, threadID: id) } } }
                var first: String?
                for await failure in group { first = first ?? failure }
                return first
            }
        }
    }

    /// Ends the tasks of a thread whose turn is over. The host has one stop for all of them, which would end a turn that just
    /// began. `turnRuns` is what the thread's own log says, which can know of it first.
    func stopTasks(thread: GoatThreadRef, client: any GoatCoreClientProtocol, turnRuns: Bool = false) async {
        guard canStopTasks, !turnRuns else { return }
        await stop(thread: thread, ids: tasks.map(\.taskID)) {
            await Self.failure { try await client.interruptThreadTurn(environmentID: thread.environmentId, threadID: thread.threadId) }
        }
    }

    private nonisolated static func failure(_ work: @Sendable () async throws -> Void) async -> String? {
        do { try await work() } catch is CancellationError { return nil } catch { return error.localizedDescription }
        return nil
    }

    /// One stop at a time for a thread. It reads "Stopping" while what it named still runs, for ten seconds at most.
    private func stop(thread: GoatThreadRef, ids: [String], _ work: () async -> String?) async {
        guard !isStopping(thread: thread) else { return }
        let request = ThreadBackgroundStopRequest(taskIDs: ids, retryAt: nil)
        stopStore.set(request, for: thread)
        let failure = await work()
        if let failure { backgroundStopFailure = failure }
        guard stopStore.request(for: thread) == request else { return }
        guard failure == nil else { return stopStore.set(nil, for: thread) }
        var sent = request
        sent.retryAt = Date().addingTimeInterval(ThreadBackgroundStopRequest.retryAfter)
        stopStore.set(sent, for: thread)
        try? await Task.sleep(for: .seconds(ThreadBackgroundStopRequest.retryAfter))
        if stopStore.request(for: thread) == sent { stopStore.set(nil, for: thread) }
    }
}
