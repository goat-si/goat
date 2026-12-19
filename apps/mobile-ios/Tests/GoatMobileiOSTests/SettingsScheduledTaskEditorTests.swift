import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Red-first behavior tests for R16-13 (GOAT 2 task editor: create vs edit, project picker vs locked,
/// fixed-context note, At a time / Interval only, Notifications, Enabled, changed-fields-only update,
/// validation, and leave guard).
/// RN truth: `SettingsScheduledTasksRouteScreen.tsx:367-1049`, `ScheduledTaskContextSections.tsx:107-153`,
/// `ScheduledTaskNotificationPolicySection.tsx:18-59`, `scheduledTasksMethods.ts:655-732` at 5f774cf45e.
@MainActor
@Suite("Scheduled task GOAT 2 editor")
struct SettingsScheduledTaskEditorTests {
    private let projects = [
        GoatScheduledTaskProject(id: "p1", title: "GOAT 2"),
        GoatScheduledTaskProject(id: "p2", title: "Docs"),
    ]

    private func makeCreateModel(
        mobileRoutineCrud: Bool? = true,
        canWrite: Bool = true,
        create: @escaping @MainActor (String, GoatScheduledTaskCreateInput) async throws -> GoatScheduledTask = { _, input in
            GoatScheduledTask(
                id: "created-1",
                projectID: input.projectID,
                title: input.title,
                prompt: input.prompt,
                enabled: input.enabled,
                schedule: input.schedule,
                notificationPolicy: input.notificationPolicy ?? "all_runs"
            )
        }
    ) -> SettingsScheduledTaskEditorModel {
        let env1 = SettingsScheduledTaskEditorEnvironment(id: "studio", label: "Mac Studio", projects: projects, timeZone: "America/Los_Angeles")
        let env2 = SettingsScheduledTaskEditorEnvironment(id: "mini", label: "Mac mini", projects: [GoatScheduledTaskProject(id: "p3", title: "Infra")], timeZone: "UTC")
        return SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(
                environmentID: "studio",
                environmentLabel: "Mac Studio",
                task: nil,
                projects: projects,
                timeZone: "America/Los_Angeles",
                mobileRoutineCrud: mobileRoutineCrud,
                canWrite: canWrite,
                availableEnvironments: [env1, env2]
            ),
            createTask: create,
            updateTask: { _, _ in fatalError("Unexpected update during create test") },
            rotateWebhookSecret: { _, _ in fatalError("Unexpected rotate during create test") }
        )
    }

    @Test func createModeAllowsProjectAndEnvironmentPickersAndOnlyFixedTimeOrInterval() async {
        var createdInputs: [(String, GoatScheduledTaskCreateInput)] = []
        let model = makeCreateModel { env, input in
            createdInputs.append((env, input))
            return GoatScheduledTask(
                id: "new-1",
                projectID: input.projectID,
                title: input.title,
                prompt: input.prompt,
                enabled: input.enabled,
                schedule: input.schedule,
                notificationPolicy: input.notificationPolicy ?? "all_runs"
            )
        }

        #expect(!model.isEditing)
        #expect(model.navigationTitle == "New scheduled task")
        #expect(model.primaryButtonTitle == "Create task")
        #expect(!model.isEnvironmentLocked)
        #expect(!model.isProjectLocked)
        #expect(model.availableScheduleModes == [.fixedTime, .interval])
        #expect(model.fixedContextNote == GoatL10n.string(.scheduledTasksFixedContextNote))

        model.selectProject("p2")
        #expect(model.draft.projectID == "p2")

        model.selectEnvironment("mini")
        #expect(model.draft.environmentID == "mini")
        #expect(model.draft.projectID == "p3")

        model.draft.title = "  Check infra  "
        model.draft.prompt = "  Verify backup jobs  "
        model.draft.scheduleMode = .interval
        model.draft.intervalMinutes = "30"
        model.draft.notificationPolicy = GoatScheduledTaskNotificationPolicy.failedRunsOnly.rawValue
        model.draft.enabled = false

        var didDismiss = false
        await model.save { didDismiss = true }
        #expect(didDismiss)
        #expect(createdInputs.count == 1)
        #expect(createdInputs[0].0 == "mini")
        #expect(createdInputs[0].1.projectID == "p3")
        #expect(createdInputs[0].1.title == "Check infra")
        #expect(createdInputs[0].1.prompt == "Verify backup jobs")
        #expect(createdInputs[0].1.schedule == .interval(everyMilliseconds: 1_800_000))
        #expect(createdInputs[0].1.notificationPolicy == "failed_runs_only")
        #expect(createdInputs[0].1.enabled == false)
    }

    @Test func editModeLocksEnvironmentAndProjectAndSendsChangedFieldsOnly() async {
        let baseline = GoatScheduledTask(
            id: "task-42",
            projectID: "p1",
            title: "Morning digest",
            prompt: GoatScheduledTaskUpdateInput.teamRoutineRedactedPrompt,
            enabled: true,
            schedule: .fixedTime(timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5]),
            notificationPolicy: "all_runs"
        )
        var sentUpdates: [(String, GoatScheduledTaskUpdateInput)] = []
        let env = SettingsScheduledTaskEditorEnvironment(id: "studio", label: "Mac Studio", projects: projects, timeZone: "UTC")
        let model = SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(
                environmentID: "studio",
                environmentLabel: "Mac Studio",
                task: baseline,
                projects: projects,
                timeZone: "UTC",
                mobileRoutineCrud: true,
                canWrite: true,
                availableEnvironments: [env]
            ),
            createTask: { _, _ in fatalError("Unexpected create during edit test") },
            updateTask: { envID, input in
                sentUpdates.append((envID, input))
                var updated = baseline
                if let title = input.title { updated.title = title }
                if let enabled = input.enabled { updated.enabled = enabled }
                return updated
            },
            rotateWebhookSecret: { _, _ in fatalError("Unexpected rotate during edit test") }
        )

        #expect(model.isEditing)
        #expect(model.navigationTitle == "Edit scheduled task")
        #expect(model.primaryButtonTitle == "Save changes")
        #expect(model.isEnvironmentLocked)
        #expect(model.isProjectLocked)
        #expect(model.availableScheduleModes == [.fixedTime, .interval])

        // Project and environment pickers ignore changes while editing.
        model.selectProject("p2")
        #expect(model.draft.projectID == "p1")

        // Change only title and enabled; prompt stays the redacted team placeholder.
        model.draft.title = "Morning digest v2"
        model.draft.enabled = false

        var didDismiss = false
        await model.save { didDismiss = true }
        #expect(didDismiss)
        #expect(sentUpdates.count == 1)
        #expect(sentUpdates[0].0 == "studio")
        #expect(sentUpdates[0].1 == GoatScheduledTaskUpdateInput(
            id: "task-42",
            title: "Morning digest v2",
            prompt: nil,
            schedule: nil,
            enabled: false,
            notificationPolicy: nil
        ))
    }

    @Test func leaveGuardBlocksOnlyWhenDirtyOrSavingAndAllowsCleanOrSavedExit() async {
        let model = makeCreateModel()
        #expect(!model.hasChanges)
        #expect(!model.shouldPreventLeave)

        var dismissed = 0
        model.requestLeave { dismissed += 1 }
        #expect(dismissed == 1)
        #expect(model.leaveGuardAlert == nil)

        model.draft.title = "Draft title"
        #expect(model.hasChanges)
        #expect(model.shouldPreventLeave)

        model.requestLeave { dismissed += 1 }
        #expect(dismissed == 1, "Dirty editor must ask before discarding")
        #expect(model.leaveGuardAlert == .discardChanges)

        model.cancelLeaveGuard()
        #expect(model.leaveGuardAlert == nil)

        model.confirmDiscard { dismissed += 1 }
        #expect(dismissed == 2)
    }

    @Test func validationRejectsIncompleteFieldsAndSubMinuteInterval() async {
        var calls = 0
        let model = makeCreateModel { _, input in
            calls += 1
            return GoatScheduledTask(id: "x", projectID: input.projectID, title: input.title, prompt: input.prompt, enabled: input.enabled, schedule: input.schedule)
        }
        await model.save {}
        #expect(calls == 0)
        #expect(model.alertError?.title == "Incomplete task")

        model.alertError = nil
        model.draft.title = "Fast poll"
        model.draft.prompt = "Check queue"
        model.draft.scheduleMode = .interval
        model.draft.intervalMinutes = "0.5"
        #expect(model.isIntervalInvalid)

        await model.save {}
        #expect(calls == 0)
        #expect(model.alertError?.title == "Incomplete task")
    }

    @Test func capabilityNilFalseOrMissingWriteDisablesSubmit() {
        #expect(!makeCreateModel(mobileRoutineCrud: nil, canWrite: true).canSubmit)
        #expect(!makeCreateModel(mobileRoutineCrud: false, canWrite: true).canSubmit)
        #expect(!makeCreateModel(mobileRoutineCrud: true, canWrite: false).canSubmit)
        #expect(makeCreateModel(mobileRoutineCrud: true, canWrite: true).canSubmit)
    }
}
