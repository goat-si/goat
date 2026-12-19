public extension PreviewGoatCoreClient {
    func loadScheduledTasks(environmentID: String) async throws -> GoatScheduledTasksResult {
        GoatScheduledTasksResult(tasks: [
            GoatScheduledTask(id: "interval", projectID: "project", title: "Check changes", enabled: true,
                              schedule: .interval(everyMilliseconds: 3_600_000)),
            GoatScheduledTask(id: "daily", projectID: "project", title: "Daily review", enabled: true,
                              schedule: .fixedTime(timeOfDay: "09:00", weekdays: nil)),
            GoatScheduledTask(id: "hook", projectID: "project", title: "Webhook", enabled: true, schedule: .webhook),
            GoatScheduledTask(id: "paused", projectID: "project", title: "Paused task", enabled: false,
                              schedule: .interval(everyMilliseconds: 86_400_000), lastRunStatus: "failed",
                              lastRunError: "Connection failed"),
        ], timeZone: "America/Los_Angeles", canToggle: true, canRunNow: true)
    }
    func setScheduledTaskEnabled(environmentID: String, taskID: String, enabled: Bool) async throws {}
    func runScheduledTaskNow(environmentID: String, taskID: String) async throws {}
}
