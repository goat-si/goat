import Foundation

/// Settings > Scheduled tasks CRUD and webhook signing-secret rotation forwarded through `CutoverGatedGoatCoreClient`.
extension CutoverGatedGoatCoreClient {
    public func readHostRoutineCrud(environmentID: String) async throws -> Bool? {
        try await ensureCutoverAllowed(operation: "reading host routine CRUD capability")
        return try await underlying.readHostRoutineCrud(environmentID: environmentID)
    }

    public func createScheduledTask(environmentID: String, input: GoatScheduledTaskCreateInput) async throws -> GoatScheduledTask {
        try await ensureCutoverAllowed(operation: "creating scheduled task")
        return try await underlying.createScheduledTask(environmentID: environmentID, input: input)
    }

    public func updateScheduledTask(environmentID: String, input: GoatScheduledTaskUpdateInput) async throws -> GoatScheduledTask {
        try await ensureCutoverAllowed(operation: "updating scheduled task")
        return try await underlying.updateScheduledTask(environmentID: environmentID, input: input)
    }

    public func deleteScheduledTask(environmentID: String, taskID: String) async throws {
        try await ensureCutoverAllowed(operation: "deleting scheduled task")
        try await underlying.deleteScheduledTask(environmentID: environmentID, taskID: taskID)
    }

    public func rotateScheduledTaskWebhookSecret(environmentID: String, taskID: String) async throws -> GoatScheduledTaskWebhookRotationResult {
        try await ensureCutoverAllowed(operation: "rotating scheduled task webhook signing secret")
        return try await underlying.rotateScheduledTaskWebhookSecret(environmentID: environmentID, taskID: taskID)
    }
}
