import Foundation

extension PreviewGoatCoreClient {
    public func subscribeThreadAgents(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadAgentRoster, any Error> {
        AsyncThrowingStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            if let forcedError = self.forcedError { continuation.finish(throwing: forcedError); return }
            let now = Date()
            let localChild = PreviewGoatCoreFixtures.sampleThreadRecords.first {
                $0.environmentID == environmentID && $0.threadID != threadID
            }?.threadID
            let remoteChild = PreviewGoatCoreFixtures.sampleThreadRecords.first { $0.environmentID == "macbookpro2" }?.threadID
            func agent(_ id: String, _ title: String, _ status: AgentStatus, workflow: Bool = false, remote: Bool = false,
                       driver: String? = nil) -> AgentSnapshot {
                AgentSnapshot(id: id, threadID: threadID, runID: "preview-run", title: title, prompt: title,
                    status: status, progress: status.isActive ? "Inspecting the results" : nil,
                    result: status == .failed ? "The requested file was unavailable." : status == .completed ? "Review complete." : nil,
                    childThreadID: workflow ? nil : localChild, remoteHost: remote ? "macbookpro2" : nil,
                    remoteThreadID: remote ? remoteChild : nil, workflowName: workflow ? title : nil,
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
            continuation.yield(ThreadAgentRoster(
                runs: [AgentRun(id: "preview-run", status: .running, ordinal: 1, startedAt: now.addingTimeInterval(-100))],
                agents: [running, done, failed, workflow, remote], hostEnvironments: ["macbookpro2": "macbookpro2"],
                metadataByAgentID: ["running": "Codex · High", "done": "Codex · Medium", "failed": "Claude · High",
                                    "remote": "Claude · High"],
                workflowGroups: [.init(workflowID: workflow.id, phases: [.init(id: "0", title: "Review", members: [done, failed])])],
                rowDetailsByAgentID: ["running": ThreadAgentRowDetails(
                    providerDriver: "codex", branch: "goat2_nt_ios_s6k", folder: "goat",
                    memoryGrantCeiling: "read", currentMemoryAccess: "read", currentMemoryReason: "ceiling")]
            ))
        }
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
