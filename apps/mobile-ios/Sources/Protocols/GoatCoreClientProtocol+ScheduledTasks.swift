public extension GoatCoreClientProtocol {
    func loadScheduledTasks(environmentID: String) async throws -> GoatScheduledTasksResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadScheduledTasks")
    }
    func setScheduledTaskEnabled(environmentID: String, taskID: String, enabled: Bool) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "setScheduledTaskEnabled")
    }
    func runScheduledTaskNow(environmentID: String, taskID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "runScheduledTaskNow")
    }
}

/// Editor operations offered to paired phones. The URL-token rotation remains desktop-only.
extension GoatCoreClientProtocol {
    func upsertScheduledTask(environmentID: String, input: MobileRoutineEdit,
                             baseline: MobileRoutineEdit?) async throws -> GoatScheduledTask {
        try await mobileLiveClient(self).saveRoutine(environmentID: environmentID, input: input, baseline: baseline)
    }

    func deleteScheduledTask(environmentID: String, taskID: String) async throws {
        try await mobileLiveClient(self).deleteRoutine(environmentID: environmentID, id: taskID)
    }

    func rotateScheduledTaskWebhookSecret(environmentID: String, taskID: String) async throws -> String? {
        try await mobileLiveClient(self).rotateWebhookSecret(environmentID: environmentID, id: taskID)
    }
}
