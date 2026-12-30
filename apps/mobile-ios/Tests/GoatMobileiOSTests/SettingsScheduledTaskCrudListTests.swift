import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Red-first behavior tests for R16-12 (CRUD list vs operational view, permission gating, delete confirm)
/// and R16-13 route registration (`SettingsScheduledTaskNew`, `SettingsScheduledTaskEdit`, keeping Branch/Model unported).
/// RN truth: `SettingsScheduledTasksRouteScreen.tsx:221-334,1202-1405` and `Stack.tsx:443-467` at 5f774cf45e.
@MainActor
@Suite("Scheduled tasks CRUD list and routes")
struct SettingsScheduledTaskCrudListTests {
    private let target = SettingsScheduledTasksTarget(id: "studio", label: "Mac Studio")
    private let sampleTask = GoatScheduledTask(
        id: "t1",
        projectID: "project",
        title: "Daily check",
        prompt: "Check CI",
        enabled: true,
        schedule: .fixedTime(timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5])
    )

    @Test func deleteAsksDeleteTaskConfirmationAndCallsDeleteOnlyAfterConfirm() async {
        var deleted: [(String, String)] = []
        let model = SettingsScheduledTasksModel(
            targets: [target],
            hasAvailableTargets: true,
            load: { _ in
                GoatScheduledTasksResult(
                    tasks: [sampleTask],
                    timeZone: "UTC",
                    canToggle: true,
                    canRunNow: true,
                    mobileRoutineCrud: true,
                    canWrite: true
                )
            },
            setEnabled: { _, _, _ in },
            runNow: { _, _ in },
            deleteTask: { env, id in deleted.append((env, id)) }
        )
        await model.refresh(target)

        model.requestDelete(target: target, task: sampleTask)
        #expect(model.pendingDelete?.title == "Delete task?")
        #expect(model.pendingDelete?.message == "Daily check")
        #expect(deleted.isEmpty, "Delete must not execute before confirmation")

        model.cancelDelete()
        #expect(model.pendingDelete == nil)
        #expect(deleted.isEmpty)

        model.requestDelete(target: target, task: sampleTask)
        await model.confirmDelete()
        #expect(deleted.count == 1)
        #expect(deleted.first?.0 == "studio")
        #expect(deleted.first?.1 == "t1")
        #expect(model.pendingDelete == nil)
        #expect(model.visibleTasks(target).isEmpty)
    }

    @MainActor private final class HostAccessBox {
        var crud: Bool? = true
        var canWrite = true
        var deleteCalls = 0
    }

    @Test func narrowedGrantOnRefreshDisablesDeleteAndCancelsPendingDelete() async {
        let host = HostAccessBox()
        let model = SettingsScheduledTasksModel(
            targets: [target],
            hasAvailableTargets: true,
            load: { _ in
                GoatScheduledTasksResult(
                    tasks: [sampleTask],
                    timeZone: "UTC",
                    canToggle: true,
                    canRunNow: true,
                    mobileRoutineCrud: true,
                    canWrite: host.canWrite
                )
            },
            setEnabled: { _, _, _ in },
            runNow: { _, _ in },
            deleteTask: { _, _ in host.deleteCalls += 1 }
        )
        await model.refresh(target)
        model.requestDelete(target: target, task: sampleTask)
        #expect(model.pendingDelete != nil)

        host.canWrite = false
        await model.refresh(target)
        #expect(!model.canCreate)
        #expect(!model.canEditRow(target))
        #expect(!model.canDeleteRow(target))
        #expect(model.pendingDelete == nil)

        await model.confirmDelete()
        #expect(host.deleteCalls == 0)
    }

    @Test func olderRefreshNeverOverwritesNewerOneOnList() async {
        let olderTask = GoatScheduledTask(
            id: "old",
            projectID: "project",
            title: "Stale task",
            prompt: "Old",
            enabled: true,
            schedule: .interval(everyMilliseconds: 60_000)
        )
        let newerTask = GoatScheduledTask(
            id: "new",
            projectID: "project",
            title: "Fresh task",
            prompt: "New",
            enabled: true,
            schedule: .interval(everyMilliseconds: 120_000)
        )

        var callCount = 0
        var firstContinuation: CheckedContinuation<GoatScheduledTasksResult, any Error>?
        let model = SettingsScheduledTasksModel(
            targets: [target],
            hasAvailableTargets: true,
            load: { _ in
                callCount += 1
                if callCount == 1 {
                    return try await withCheckedThrowingContinuation { continuation in
                        firstContinuation = continuation
                    }
                }
                return GoatScheduledTasksResult(
                    tasks: [newerTask],
                    timeZone: "UTC",
                    canToggle: true,
                    canRunNow: true,
                    mobileRoutineCrud: false,
                    canWrite: false
                )
            },
            setEnabled: { _, _, _ in },
            runNow: { _, _ in }
        )

        let firstTask = Task { await model.refresh(target) }
        while firstContinuation == nil { await Task.yield() }

        // Newer refresh finishes first.
        await model.refresh(target)
        #expect(model.visibleTasks(target).map(\.id) == ["new"])
        #expect(!model.isCrudMode(target))

        // Older refresh finishes afterward and must be ignored.
        firstContinuation?.resume(returning: GoatScheduledTasksResult(
            tasks: [olderTask],
            timeZone: "UTC",
            canToggle: true,
            canRunNow: true,
            mobileRoutineCrud: true,
            canWrite: true
        ))
        await firstTask.value

        #expect(model.visibleTasks(target).map(\.id) == ["new"])
        #expect(!model.isCrudMode(target))
        #expect(!model.canCreate)
    }
}
