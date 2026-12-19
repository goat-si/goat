import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Scheduled tasks presentation")
struct SettingsScheduledTasksTests {
    @Test func intervalDescriptionUsesWholeUnits() {
        #expect(ScheduledTaskPresentation.interval(milliseconds: 3_600_000) == "Every hour")
        #expect(ScheduledTaskPresentation.interval(milliseconds: 90_000) == "Every 1 minute 30 seconds")
    }

    @Test func runConfirmationNamesRoutineAndMachine() {
        let copy = ScheduledTaskPresentation.confirmation(title: "Review", machine: "Studio")
        #expect(copy.title == "Run routine on Studio?")
        #expect(copy.message == "Start “Review” now on Studio?")
        #expect(copy.confirm == "Run on Studio")
        #expect(copy.cancel == "Cancel")
    }

    @Test @MainActor func projectScopeFiltersLoadedTasks() async {
        let client = PreviewGoatCoreClient()
        let target = SettingsScheduledTasksTarget(id: "one", label: "Studio", projectIDs: ["different"])
        let model = SettingsScheduledTasksModel(client: client, targets: [target], hasAvailableTargets: true)
        await model.refresh(target)
        #expect(model.visibleTasks(target).isEmpty)
        let all = SettingsScheduledTasksTarget(id: "one", label: "Studio")
        #expect(model.visibleTasks(all).count == 4)
    }

    @Test func legacyAndStructuredRunLabels() {
        var task = GoatScheduledTask(id: "1", projectID: "p", title: "Check", enabled: true,
                                     schedule: .webhook, lastRunStatus: "succeeded")
        #expect(ScheduledTaskPresentation.run(task).label == "Dispatched (legacy)")
        task.lastRun = GoatScheduledTaskRun(status: "failed", dispatchStatus: "failed")
        task.lastRunError = "failed"
        #expect(ScheduledTaskPresentation.run(task).label == "Dispatch failed")
        #expect(ScheduledTaskPresentation.run(task).error == nil)
    }

    @Test func invalidNextRunAndOverdue() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        #expect(ScheduledTaskPresentation.nextRun("not a date", now: now) == "Next run unavailable")
        #expect(ScheduledTaskPresentation.nextRun("2020-01-01T00:00:00Z", now: now) == "Next run due")
    }

    @Test func scheduleDistinguishesWeekdaysAndWebhook() {
        let task = GoatScheduledTask(id: "1", projectID: "p", title: "Check", enabled: true,
                                     schedule: .fixedTime(timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5]),
                                     nextRunAt: "2027-01-15T17:00:00Z")
        let text = ScheduledTaskPresentation.schedule(task: task, timeZone: "America/Los_Angeles")
        #expect(text.hasPrefix("Weekdays at "))
        #expect(text.hasSuffix(" PST"))
    }
}
