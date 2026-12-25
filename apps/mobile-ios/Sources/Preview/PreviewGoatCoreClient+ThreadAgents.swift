import Foundation

/// The demo host's agent child threads: one per non-workflow agent, opened from the Agents sheet.
final class PreviewAgentChildren: @unchecked Sendable {
    private let lock = NSLock()
    private var summaries: [String: ThreadSummary] = [:]
    private var listeners: [String: [UUID: AsyncThrowingStream<ThreadAgentRoster, any Error>.Continuation]] = [:]

    var all: [ThreadSummary] { lock.withLock { Array(summaries.values) } }
    func contains(_ threadID: String) -> Bool { lock.withLock { summaries[threadID] != nil } }
    func register(_ summary: ThreadSummary) { lock.withLock { summaries[summary.id] = summary } }

    func add(_ continuation: AsyncThrowingStream<ThreadAgentRoster, any Error>.Continuation, for threadID: String) -> UUID {
        let id = UUID()
        lock.withLock { listeners[threadID, default: [:]][id] = continuation }
        return id
    }

    func remove(_ id: UUID, for threadID: String) {
        _ = lock.withLock { listeners[threadID]?.removeValue(forKey: id) }
    }

    func publish(_ roster: ThreadAgentRoster, for threadID: String) {
        let open = lock.withLock { Array((listeners[threadID] ?? [:]).values) }
        for continuation in open { continuation.yield(roster) }
    }
}

extension PreviewGoatCoreClient {
    /// Each non-workflow agent opens its own child thread, titled by the agent, whose feed is the agent's prompt and
    /// progress, and which has no agents of its own. After a background Stop the parent's working agents read as
    /// stopped (the host interrupts them with the turn), so the list agrees with the background work.
    public func subscribeThreadAgents(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadAgentRoster, any Error> {
        AsyncThrowingStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            if let forcedError = self.forcedError { continuation.finish(throwing: forcedError); return }
            let id = agentChildren.add(continuation, for: threadID)
            continuation.onTermination = { [agentChildren] _ in agentChildren.remove(id, for: threadID) }
            continuation.yield(previewAgentRoster(environmentID: environmentID, threadID: threadID))
        }
    }

    /// The roster the demo host reports now for `threadID`.
    func previewAgentRoster(environmentID: String, threadID: String) -> ThreadAgentRoster {
        guard !agentChildren.contains(threadID), demoMode == nil else {
            return ThreadAgentRoster(runs: [], agents: [], hostEnvironments: [:], metadataByAgentID: [:], workflowGroups: [])
        }
        let machine = environmentID.isEmpty
            ? (lock.withLock { (snapshot.threads + page2Threads).first { $0.id == threadID }?.machineID } ?? "")
            : environmentID
        let stopped = backgroundWork.isStopped(threadID)
        let now = Date()
        func agent(_ id: String, _ title: String, _ status: AgentStatus, workflow: Bool = false, remote: Bool = false,
                   driver: String? = nil) -> AgentSnapshot {
            let status = stopped && status.isActive ? AgentStatus.interrupted : status
            let child = workflow ? nil : previewAgentChild(parent: threadID, agentID: id, title: title,
                                                           machine: remote ? "macbookpro2" : machine, status: status)
            return AgentSnapshot(id: id, threadID: threadID, runID: "preview-run", title: title, prompt: title,
                status: status, progress: status.isActive ? "Inspecting the results" : nil,
                result: status == .failed ? "The requested file was unavailable." : status == .completed ? "Review complete." : nil,
                childThreadID: remote ? nil : child, remoteHost: remote ? "macbookpro2" : nil,
                remoteThreadID: remote ? child : nil, workflowName: workflow ? title : nil,
                isWorkflow: workflow, origin: workflow ? .providerNative : .appOwned,
                driver: workflow ? "claudeAgent" : driver, nativeTaskID: workflow ? "preview-task" : nil,
                nativeRefStrong: workflow, startedAt: now.addingTimeInterval(-90),
                completedAt: status.isTerminal ? now.addingTimeInterval(-20) : nil, updatedAt: now)
        }
        let running = agent("running", "Inspect sources", .running, driver: "codex")
        let done = agent("done", "Review navigation", .completed, driver: "codex")
        let failed = agent("failed", "Check tests", .failed, driver: "claudeAgent")
        let remote = agent("remote", "Inspect remote host", .running, remote: true)
        let workflow = agent("workflow", "Release checks", .running, workflow: true)
        return ThreadAgentRoster(
            runs: [AgentRun(id: "preview-run", status: stopped ? .interrupted : .running, ordinal: 1,
                            startedAt: now.addingTimeInterval(-100))],
            agents: [running, done, failed, workflow, remote], hostEnvironments: ["macbookpro2": "macbookpro2"],
            metadataByAgentID: ["running": "Codex · High", "done": "Codex · Medium", "failed": "Claude · High",
                                "remote": "Claude · High"],
            workflowGroups: [.init(workflowID: workflow.id, phases: [.init(id: "0", title: "Review", members: [done, failed])])],
            rowDetailsByAgentID: ["running": ThreadAgentRowDetails(
                providerDriver: "codex", branch: "goat2_nt_ios_s6k", folder: "goat",
                memoryGrantCeiling: "read", currentMemoryAccess: "read", currentMemoryReason: "ceiling")]
        )
    }

    /// Registers the agent's child thread once, with the agent's prompt and progress as its feed.
    private func previewAgentChild(parent: String, agentID: String, title: String, machine: String, status: AgentStatus) -> String {
        let childID = "\(parent)-agent-\(agentID)"
        guard !agentChildren.contains(childID) else { return childID }
        let summary = lock.withLock { () -> ThreadSummary in
            let projectID = (snapshot.threads + page2Threads).first { $0.id == parent }?.projectID ?? ""
            let record = PreviewThreadRecord(
                environmentID: machine, threadID: childID, projectID: projectID, title: title,
                status: status.isActive ? .working : status == .failed ? .failed : .ready,
                updatedAtMs: PreviewGoatCoreFixtures.agoMs(0)
            )
            let now = Date()
            func message(_ role: ThreadMessageRole, _ author: String, _ body: String, _ ago: TimeInterval) -> ThreadMessageItem {
                ThreadMessageItem(id: "\(childID)-\(role)", role: role, authorLabel: author, body: body, timestampLabel: "",
                                  isStreaming: false, createdAt: now.addingTimeInterval(-ago), updatedAt: now.addingTimeInterval(-ago))
            }
            let reply = status == .failed ? "The requested file was unavailable."
                : status == .completed ? "Review complete." : "Inspecting the results."
            messagesByThreadID[childID] = [message(.user, "You", title, 90), message(.assistant, "Agent", reply, 30)]
            return record.summary(projects: PreviewGoatCoreFixtures.sampleProjects, machines: snapshot.machines)
        }
        agentChildren.register(summary)
        return childID
    }

    public func canStopThreadAgents(environmentID: String) async throws -> Bool {
        if let forcedError { throw forcedError }
        return true
    }

    public func stopThreadAgent(environmentID: String, target: AgentStopTarget) async throws {
        if let forcedError { throw forcedError }
        throw GoatCoreError.rpcFailure(message: "Stopping agents is unavailable in preview.")
    }
}
