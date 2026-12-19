extension DeferredLiveGoatCoreClient {
    func loadScheduledTasks(environmentID: String) async throws -> GoatScheduledTasksResult {
        try await resolveForPenPairing().loadScheduledTasks(environmentID: environmentID)
    }
    func setScheduledTaskEnabled(environmentID: String, taskID: String, enabled: Bool) async throws {
        try await resolveForPenPairing().setScheduledTaskEnabled(environmentID: environmentID, taskID: taskID, enabled: enabled)
    }
    func runScheduledTaskNow(environmentID: String, taskID: String) async throws {
        try await resolveForPenPairing().runScheduledTaskNow(environmentID: environmentID, taskID: taskID)
    }
}
