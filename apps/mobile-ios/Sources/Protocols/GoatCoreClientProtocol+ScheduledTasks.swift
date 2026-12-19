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
