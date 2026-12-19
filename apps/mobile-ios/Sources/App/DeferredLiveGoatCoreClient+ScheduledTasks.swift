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
    func readHostRoutineCrud(environmentID: String) async throws -> Bool? {
        try await resolveForPenPairing().readHostRoutineCrud(environmentID: environmentID)
    }
    func createScheduledTask(environmentID: String, input: GoatScheduledTaskCreateInput) async throws -> GoatScheduledTask {
        try await resolveForPenPairing().createScheduledTask(environmentID: environmentID, input: input)
    }
    func updateScheduledTask(environmentID: String, input: GoatScheduledTaskUpdateInput) async throws -> GoatScheduledTask {
        try await resolveForPenPairing().updateScheduledTask(environmentID: environmentID, input: input)
    }
    func deleteScheduledTask(environmentID: String, taskID: String) async throws {
        try await resolveForPenPairing().deleteScheduledTask(environmentID: environmentID, taskID: taskID)
    }
    func rotateScheduledTaskWebhookSecret(environmentID: String, taskID: String) async throws -> GoatScheduledTaskWebhookRotationResult {
        try await resolveForPenPairing().rotateScheduledTaskWebhookSecret(environmentID: environmentID, taskID: taskID)
    }
}
