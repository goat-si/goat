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

    @Test @MainActor func permissionGatesAndWebhookPreventActions() async {
        var calls: [String] = []
        let task = GoatScheduledTask(id: "hook", projectID: "p", title: "Hook", enabled: true, schedule: .webhook)
        let target = SettingsScheduledTasksTarget(id: "env", label: "Studio")
        let model = SettingsScheduledTasksModel(targets: [target], hasAvailableTargets: true,
            load: { _ in GoatScheduledTasksResult(tasks: [task], timeZone: nil, canToggle: false, canRunNow: true) },
            setEnabled: { _, _, _ in calls.append("toggle") }, runNow: { _, _ in calls.append("run") })
        await model.refresh(target)
        await model.setEnabled(false, target: target, task: task)
        await model.runNow(target: target, task: task)
        #expect(calls.isEmpty)
    }

    @Test @MainActor func actionsUseTargetAndReportErrors() async {
        struct Failure: LocalizedError { var errorDescription: String? { "offline" } }
        var calls: [String] = []
        let task = GoatScheduledTask(id: "task", projectID: "p", title: "Check", enabled: true,
                                     schedule: .interval(everyMilliseconds: 60_000))
        let target = SettingsScheduledTasksTarget(id: "env", label: "Studio")
        let model = SettingsScheduledTasksModel(targets: [target], hasAvailableTargets: true,
            load: { _ in GoatScheduledTasksResult(tasks: [task], timeZone: nil, canToggle: true, canRunNow: true) },
            setEnabled: { env, id, enabled in calls.append("\(env):\(id):\(enabled)"); throw Failure() },
            runNow: { env, id in calls.append("\(env):\(id)"); throw Failure() })
        await model.refresh(target)
        await model.setEnabled(false, target: target, task: task)
        #expect(model.actionError(target, task) == "Could not pause routine: offline")
        await model.runNow(target: target, task: task)
        #expect(model.actionError(target, task) == "Could not start routine: offline")
        #expect(calls == ["env:task:false", "env:task"])
    }
}

extension SettingsScheduledTasksTests {
    /// RN scheduleTimeZoneLabel names UTC before it reads the next run (scheduledTaskTimeZone.ts:10-11), so an
    /// unreadable nextRunAt still shows UTC; another zone with an unreadable run date shows no label.
    @Test func utcLabelDoesNotNeedAReadableNextRun() {
        let task = GoatScheduledTask(id: "1", projectID: "p", title: "Check", enabled: true,
                                     schedule: .fixedTime(timeOfDay: "09:00", weekdays: nil), nextRunAt: "not a date")
        #expect(ScheduledTaskPresentation.schedule(task: task, timeZone: "Etc/UTC").hasSuffix(" UTC"))
        #expect(ScheduledTaskPresentation.schedule(task: task, timeZone: "GMT").hasSuffix(" UTC"))
        #expect(!ScheduledTaskPresentation.schedule(task: task, timeZone: "America/Los_Angeles").contains("P"))
    }
}
