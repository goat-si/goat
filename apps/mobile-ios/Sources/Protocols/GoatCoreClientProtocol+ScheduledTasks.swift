import Foundation

/// Scheduled tasks & GOAT 2 routine CRUD calls (RN hostRoutineCrud.ts:21-143 and
/// packages/client-runtime/src/goat2/scheduledTasksMethods.ts:655-813).
/// Live-client wiring belongs to the live-client lane (R16-09); every default fails closed with `coreBindingNotAttached`.
public protocol GoatCoreScheduledTasksCalling: Sendable {
    func loadScheduledTasks(environmentID: String) async throws -> GoatScheduledTasksResult
    func setScheduledTaskEnabled(environmentID: String, taskID: String, enabled: Bool) async throws
    func runScheduledTaskNow(environmentID: String, taskID: String) async throws
    func readHostRoutineCrud(environmentID: String) async throws -> Bool?
    func createScheduledTask(environmentID: String, input: GoatScheduledTaskCreateInput) async throws -> GoatScheduledTask
    func updateScheduledTask(environmentID: String, input: GoatScheduledTaskUpdateInput) async throws -> GoatScheduledTask
    func deleteScheduledTask(environmentID: String, taskID: String) async throws
    func rotateScheduledTaskWebhookSecret(environmentID: String, taskID: String) async throws -> GoatScheduledTaskWebhookRotationResult
}

public extension GoatCoreScheduledTasksCalling {
    func loadScheduledTasks(environmentID: String) async throws -> GoatScheduledTasksResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadScheduledTasks")
    }
    func setScheduledTaskEnabled(environmentID: String, taskID: String, enabled: Bool) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "setScheduledTaskEnabled")
    }
    func runScheduledTaskNow(environmentID: String, taskID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "runScheduledTaskNow")
    }
    func readHostRoutineCrud(environmentID: String) async throws -> Bool? {
        throw GoatCoreError.coreBindingNotAttached(operation: "readHostRoutineCrud")
    }
    func createScheduledTask(environmentID: String, input: GoatScheduledTaskCreateInput) async throws -> GoatScheduledTask {
        throw GoatCoreError.coreBindingNotAttached(operation: "createScheduledTask")
    }
    func updateScheduledTask(environmentID: String, input: GoatScheduledTaskUpdateInput) async throws -> GoatScheduledTask {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateScheduledTask")
    }
    func deleteScheduledTask(environmentID: String, taskID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "deleteScheduledTask")
    }
    func rotateScheduledTaskWebhookSecret(environmentID: String, taskID: String) async throws -> GoatScheduledTaskWebhookRotationResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "rotateScheduledTaskWebhookSecret")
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
