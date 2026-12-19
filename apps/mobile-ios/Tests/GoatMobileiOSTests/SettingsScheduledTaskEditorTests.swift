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
            rotateWebhookSecret: { _, _ in fatalError("Unexpected rotate during create test") },
            loadTasks: { id in
                .init(tasks: [], projects: id == "mini" ? env2.projects : env1.projects, timeZone: "UTC",
                      canToggle: true, canRunNow: true, mobileRoutineCrud: mobileRoutineCrud, canWrite: canWrite)
            }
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
        #expect(!model.canSubmit)
        await model.refreshAccess()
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

    @MainActor private final class EditorAccessBox {
        var crud: Bool? = true
        var canWrite = true
        var updateCalls = 0
    }

    @Test func narrowedGrantDuringEditingDisablesSave() async {
        let baseline = GoatScheduledTask(
            id: "task-narrow",
            projectID: "p1",
            title: "Nightly",
            prompt: "Check logs",
            enabled: true,
            schedule: .interval(everyMilliseconds: 300_000),
            notificationPolicy: "all_runs"
        )
        let host = EditorAccessBox()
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
            createTask: { _, _ in fatalError("Unexpected create") },
            updateTask: { _, _ in
                host.updateCalls += 1
                return baseline
            },
            rotateWebhookSecret: { _, _ in fatalError("Unexpected rotate") },
            loadTasks: { _ in
                GoatScheduledTasksResult(
                    tasks: [baseline],
                    projects: self.projects,
                    timeZone: "UTC",
                    canToggle: true,
                    canRunNow: true,
                    mobileRoutineCrud: host.crud,
                    canWrite: host.canWrite
                )
            },
            readRoutineCrud: { _ in host.crud }
        )

        #expect(model.canSubmit)
        model.draft.title = "Nightly v2"

        // Narrowed settings:write during editing must disable Save and block submission.
        host.canWrite = false
        await model.refreshAccess()
        #expect(!model.canManage)
        #expect(!model.canSubmit)

        var didSave = false
        await model.save { didSave = true }
        #expect(!didSave)
        #expect(host.updateCalls == 0)

        // Losing mobileRoutineCrud flag also disables Save even if write is restored.
        host.canWrite = true
        host.crud = false
        await model.refreshAccess()
        #expect(!model.canManage)
        #expect(!model.canSubmit)
    }

    @Test func disconnectDuringEditingMarksUnavailableAndReconnectReReadsAccess() async {
        let baseline = GoatScheduledTask(
            id: "task-disc",
            projectID: "p1",
            title: "Hourly",
            prompt: "Run checks",
            enabled: true,
            schedule: .interval(everyMilliseconds: 3_600_000)
        )
        let host = EditorAccessBox()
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
            createTask: { _, _ in fatalError("Unexpected create") },
            updateTask: { _, _ in baseline },
            rotateWebhookSecret: { _, _ in fatalError("Unexpected rotate") },
            loadTasks: { _ in
                GoatScheduledTasksResult(
                    tasks: [baseline],
                    projects: self.projects,
                    timeZone: "UTC",
                    canToggle: true,
                    canRunNow: true,
                    mobileRoutineCrud: host.crud,
                    canWrite: host.canWrite
                )
            },
            readRoutineCrud: { _ in host.crud }
        )

        await model.syncConnectionStates([SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online)])
        #expect(!model.environmentUnavailable)
        #expect(model.canSubmit)

        // Disconnect marks unavailable and clears capability immediately.
        await model.syncConnectionStates([SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .offline)])
        #expect(model.environmentUnavailable)
        #expect(!model.canManage)
        #expect(!model.canSubmit)

        // Reconnect re-reads live capability and grants.
        host.crud = true
        host.canWrite = false
        await model.syncConnectionStates([SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online)])
        #expect(!model.environmentUnavailable)
        #expect(model.mobileRoutineCrud == true)
        #expect(!model.canWrite)
        #expect(!model.canSubmit)
    }

    @Test func olderAccessRefreshNeverOverwritesNewerOneOnEditor() async {
        let baseline = GoatScheduledTask(
            id: "task-gen",
            projectID: "p1",
            title: "Digest",
            prompt: "Summarize",
            enabled: true,
            schedule: .interval(everyMilliseconds: 600_000)
        )
        var callCount = 0
        var firstContinuation: CheckedContinuation<GoatScheduledTasksResult, any Error>?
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
            createTask: { _, _ in fatalError("Unexpected create") },
            updateTask: { _, _ in baseline },
            rotateWebhookSecret: { _, _ in fatalError("Unexpected rotate") },
            loadTasks: { _ in
                callCount += 1
                if callCount == 1 {
                    return try await withCheckedThrowingContinuation { continuation in
                        firstContinuation = continuation
                    }
                }
                return GoatScheduledTasksResult(
                    tasks: [baseline],
                    projects: self.projects,
                    timeZone: "UTC",
                    canToggle: true,
                    canRunNow: true,
                    mobileRoutineCrud: true,
                    canWrite: false
                )
            }
        )

        let firstTask = Task { await model.refreshAccess() }
        while firstContinuation == nil { await Task.yield() }

        // Newer refresh narrows write grant and finishes first.
        await model.refreshAccess()
        #expect(!model.canWrite)
        #expect(!model.canSubmit)

        // Stale refresh returns writable=true afterward and must be ignored.
        firstContinuation?.resume(returning: GoatScheduledTasksResult(
            tasks: [baseline],
            projects: projects,
            timeZone: "UTC",
            canToggle: true,
            canRunNow: true,
            mobileRoutineCrud: true,
            canWrite: true
        ))
        await firstTask.value

        #expect(!model.canWrite)
        #expect(!model.canSubmit)
    }

    @Test func editingOnlyNameOfSubMinuteIntervalTaskOmitsScheduleFromUpdate() async {
        let baseline = GoatScheduledTask(
            id: "submin-1",
            projectID: "p1",
            title: "Fast heartbeat",
            prompt: "Ping worker",
            enabled: true,
            schedule: .interval(everyMilliseconds: 30_000),
            notificationPolicy: "all_runs"
        )
        @MainActor final class Capture { var updates: [(String, GoatScheduledTaskUpdateInput)] = [] }
        let capture = Capture()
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
            createTask: { _, _ in fatalError("Unexpected create") },
            updateTask: { envID, input in
                capture.updates.append((envID, input))
                var updated = baseline
                if let title = input.title { updated.title = title }
                if let schedule = input.schedule { updated.schedule = schedule }
                return updated
            },
            rotateWebhookSecret: { _, _ in fatalError("Unexpected rotate") }
        )

        #expect(model.draft.intervalMinutes == "0.5")
        #expect(!model.hasChanges)
        #expect(!model.isIntervalInvalid)

        model.draft.title = "Fast heartbeat renamed"
        var didSave = false
        await model.save { didSave = true }
        #expect(didSave)
        #expect(capture.updates.count == 1)
        #expect(capture.updates[0].1 == GoatScheduledTaskUpdateInput(
            id: "submin-1",
            title: "Fast heartbeat renamed",
            prompt: nil,
            schedule: nil,
            enabled: nil,
            notificationPolicy: nil
        ))
    }

    @Test func explicitlyEditingSubMinuteIntervalValidatesAndSendsChangedSchedule() async {
        let baseline = GoatScheduledTask(
            id: "submin-2",
            projectID: "p1",
            title: "Fast heartbeat",
            prompt: "Ping worker",
            enabled: true,
            schedule: .interval(everyMilliseconds: 30_000),
            notificationPolicy: "all_runs"
        )
        @MainActor final class Capture { var updates: [GoatScheduledTaskUpdateInput] = [] }
        let capture = Capture()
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
            createTask: { _, _ in fatalError("Unexpected create") },
            updateTask: { _, input in
                capture.updates.append(input)
                var updated = baseline
                if let schedule = input.schedule { updated.schedule = schedule }
                return updated
            },
            rotateWebhookSecret: { _, _ in fatalError("Unexpected rotate") }
        )

        // Editing to another sub-minute value fails validation.
        model.draft.intervalMinutes = "0.25"
        #expect(model.isIntervalInvalid)
        await model.save {}
        #expect(capture.updates.isEmpty)
        #expect(model.alertError?.title == "Incomplete task")

        // Editing to 1 minute is valid and sends the updated schedule.
        model.alertError = nil
        model.draft.intervalMinutes = "1"
        #expect(!model.isIntervalInvalid)
        var didSave = false
        await model.save { didSave = true }
        #expect(didSave)
        #expect(capture.updates.count == 1)
        #expect(capture.updates[0].schedule == .interval(everyMilliseconds: 60_000))
    }

    @Test func editorStoreConsumesSessionSoLaterDeepLinkedNewResolvesFreshState() async {
        let store = SettingsScheduledTaskEditorStore()
        let staleProjects = [GoatScheduledTaskProject(id: "stale-proj", title: "Stale Project")]
        let staleEnv = SettingsScheduledTaskEditorEnvironment(
            id: "studio",
            label: "Mac Studio",
            projects: staleProjects,
            timeZone: "UTC"
        )
        store.start(
            SettingsScheduledTaskEditorSession(
                environmentID: "studio",
                environmentLabel: "Mac Studio",
                task: nil,
                projects: staleProjects,
                timeZone: "UTC",
                mobileRoutineCrud: true,
                canWrite: true,
                availableEnvironments: [staleEnv]
            ),
            onDidMutate: { _ in }
        )
        let machines = [SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online)]

        // First open consumes the handoff session and clears both session and mutation callback.
        let first = await SettingsScheduledTaskEditorRouteHost.resolveModel(
            mode: .create,
            store: store,
            client: PreviewGoatCoreClient(),
            machines: { machines }
        )
        #expect(first?.projects.map(\.id) == ["stale-proj"])
        #expect(store.session == nil)
        #expect(store.onDidMutate == nil)

        // Later deep-linked New must not reopen the stale session; it fetches fresh projects from the host.
        let second = await SettingsScheduledTaskEditorRouteHost.resolveModel(
            mode: .create,
            store: store,
            client: PreviewGoatCoreClient(),
            machines: { machines }
        )
        #expect(second?.projects.map(\.id) == ["project", "docs"])

        // Deep-linked New when the host no longer supports CRUD fails closed (nil) rather than reusing stale capability.
        let third = await SettingsScheduledTaskEditorRouteHost.resolveModel(
            mode: .create,
            store: store,
            client: UnconfiguredGoatCoreClient(),
            machines: { machines }
        )
        #expect(third == nil)
    }
}
