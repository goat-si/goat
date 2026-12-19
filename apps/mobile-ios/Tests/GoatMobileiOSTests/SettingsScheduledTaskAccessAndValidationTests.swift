import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Red-first regression tests for scheduled-tasks live access syncing, capability resolution,
/// initialization disconnect guards, and safe interval validation.
/// RN truth at 5f774cf45e:
/// - `SettingsScheduledTasksRouteScreen.tsx:221-231,383-398,669-675,992-1003`
/// - `state/hostRoutineCrud.ts:65-105`
/// - `scheduledTaskDraft.ts:123-177`
@MainActor
@Suite("Scheduled tasks access and validation")
struct SettingsScheduledTaskAccessAndValidationTests {
    private let target = SettingsScheduledTasksTarget(id: "studio", label: "Mac Studio")
    private let projects = [GoatScheduledTaskProject(id: "p1", title: "GOAT 2")]
    private let sampleTask = GoatScheduledTask(
        id: "t1",
        projectID: "p1",
        title: "Daily check",
        prompt: "Check CI",
        enabled: true,
        schedule: .interval(everyMilliseconds: 300_000)
    )

    @MainActor
    private final class MutableHostState {
        var crud: Bool? = true
        var loadedCrud: Bool? = true
        var canWrite = true
    }

    @Test func listReReadsCapabilityAndWriteGrantWhenOnlineMachineUpdatesWithoutStatusChange() async {
        let host = MutableHostState()
        let model = SettingsScheduledTasksModel(
            targets: [target],
            hasAvailableTargets: true,
            load: { _ in
                GoatScheduledTasksResult(
                    tasks: [self.sampleTask],
                    projects: self.projects,
                    timeZone: "UTC",
                    canToggle: true,
                    canRunNow: true,
                    mobileRoutineCrud: host.loadedCrud,
                    canWrite: host.canWrite
                )
            },
            readRoutineCrud: { _ in host.crud },
            setEnabled: { _, _, _ in },
            runNow: { _, _ in }
        )

        await model.refresh(target)
        await model.syncConnectionStates([SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online)])
        #expect(model.isCrudMode(target))
        #expect(model.canManage(target))
        #expect(model.canCreate)
        #expect(model.canEditRow(target))
        #expect(model.canDeleteRow(target))

        // Narrow settings:write while machine stays online with the same status and routeKind (label changes).
        host.canWrite = false
        await model.syncConnectionStates([SettingsMachineRecord(id: "studio", label: "Mac Studio Office", status: .online)])
        #expect(model.isCrudMode(target))
        #expect(!model.canWrite(target))
        #expect(!model.canManage(target))
        #expect(!model.canCreate)
        #expect(!model.canEditRow(target))
        #expect(!model.canDeleteRow(target))
        #expect(model.sectionFooter(target) == "Settings write permission is required on this device.")

        // Capability drops to false while machine stays online with unchanged machine record.
        host.canWrite = true
        host.crud = false
        host.loadedCrud = false
        await model.syncConnectionStates([SettingsMachineRecord(id: "studio", label: "Mac Studio Office", status: .online)])
        #expect(!model.isCrudMode(target))
        #expect(!model.canManage(target))
        #expect(!model.canCreate)
        #expect(model.sectionFooter(target) == "Create, edit, or delete routines on desktop.")
    }

    @Test func editorReReadsCapabilityAndWriteGrantWhenOnlineMachineUpdatesWithoutStatusChange() async {
        let host = MutableHostState()
        let env = SettingsScheduledTaskEditorEnvironment(id: "studio", label: "Mac Studio", projects: projects, timeZone: "UTC")
        let model = SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(
                environmentID: "studio",
                environmentLabel: "Mac Studio",
                task: sampleTask,
                projects: projects,
                timeZone: "UTC",
                mobileRoutineCrud: true,
                canWrite: true,
                availableEnvironments: [env]
            ),
            createTask: { _, _ in fatalError("Unexpected create") },
            updateTask: { _, _ in self.sampleTask },
            rotateWebhookSecret: { _, _ in fatalError("Unexpected rotate") },
            loadTasks: { _ in
                GoatScheduledTasksResult(
                    tasks: [self.sampleTask],
                    projects: self.projects,
                    timeZone: "UTC",
                    canToggle: true,
                    canRunNow: true,
                    mobileRoutineCrud: host.loadedCrud,
                    canWrite: host.canWrite
                )
            },
            readRoutineCrud: { _ in host.crud }
        )

        await model.syncConnectionStates([SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online)])
        #expect(!model.environmentUnavailable)
        #expect(model.canManage)
        #expect(model.canSubmit)

        // Narrow settings:write while machine stays online with unchanged status and routeKind.
        host.canWrite = false
        await model.syncConnectionStates([SettingsMachineRecord(id: "studio", label: "Mac Studio Office", status: .online)])
        #expect(!model.environmentUnavailable)
        #expect(!model.canWrite)
        #expect(!model.canManage)
        #expect(!model.canSubmit)

        // Disable host_status.mobileRoutineCrud while machine stays online with unchanged record.
        host.canWrite = true
        host.crud = false
        host.loadedCrud = false
        await model.syncConnectionStates([SettingsMachineRecord(id: "studio", label: "Mac Studio Office", status: .online)])
        #expect(!model.environmentUnavailable)
        #expect(model.mobileRoutineCrud == false)
        #expect(!model.canManage)
        #expect(!model.canSubmit)
    }

    @Test func explicitFalseLoadedCapabilityWinsOverTrueHostFlagOnList() async {
        let host = MutableHostState()
        host.loadedCrud = false
        host.crud = true
        host.canWrite = true
        let model = SettingsScheduledTasksModel(
            targets: [target],
            hasAvailableTargets: true,
            load: { _ in
                GoatScheduledTasksResult(
                    tasks: [self.sampleTask],
                    projects: self.projects,
                    timeZone: "UTC",
                    canToggle: true,
                    canRunNow: true,
                    mobileRoutineCrud: host.loadedCrud,
                    canWrite: host.canWrite
                )
            },
            readRoutineCrud: { _ in host.crud },
            setEnabled: { _, _, _ in },
            runNow: { _, _ in }
        )

        // Loaded flag false must win over hostFlag == true (never promoted to true).
        await model.refresh(target)
        #expect(!model.isCrudMode(target))
        #expect(!model.canManage(target))
        #expect(!model.canCreate)
        #expect(!model.canEditRow(target))
        #expect(!model.canDeleteRow(target))
        #expect(model.sectionFooter(target) == "Create, edit, or delete routines on desktop.")

        // Host flag false must also win over loaded flag true.
        host.loadedCrud = true
        host.crud = false
        await model.refresh(target)
        #expect(!model.isCrudMode(target))
        #expect(!model.canManage(target))
        #expect(!model.canCreate)

        // Matching deep-link rule: nil host flag with loaded flag true preserves true; nil + nil stays closed.
        host.loadedCrud = true
        host.crud = nil
        await model.refresh(target)
        #expect(model.isCrudMode(target))
        #expect(model.canManage(target))

        host.loadedCrud = nil
        host.crud = nil
        await model.refresh(target)
        #expect(!model.isCrudMode(target))
        #expect(!model.canManage(target))
    }

    @Test func explicitFalseLoadedCapabilityWinsOverTrueHostFlagOnEditor() async {
        let host = MutableHostState()
        host.loadedCrud = false
        host.crud = true
        host.canWrite = true
        let env = SettingsScheduledTaskEditorEnvironment(id: "studio", label: "Mac Studio", projects: projects, timeZone: "UTC")
        let model = SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(
                environmentID: "studio",
                environmentLabel: "Mac Studio",
                task: sampleTask,
                projects: projects,
                timeZone: "UTC",
                mobileRoutineCrud: true,
                canWrite: true,
                availableEnvironments: [env]
            ),
            createTask: { _, _ in fatalError("Unexpected create") },
            updateTask: { _, _ in self.sampleTask },
            rotateWebhookSecret: { _, _ in fatalError("Unexpected rotate") },
            loadTasks: { _ in
                GoatScheduledTasksResult(
                    tasks: [self.sampleTask],
                    projects: self.projects,
                    timeZone: "UTC",
                    canToggle: true,
                    canRunNow: true,
                    mobileRoutineCrud: host.loadedCrud,
                    canWrite: host.canWrite
                )
            },
            readRoutineCrud: { _ in host.crud }
        )

        // Loaded flag false must win over hostFlag == true (never promoted to true).
        await model.refreshAccess()
        #expect(model.mobileRoutineCrud == false)
        #expect(!model.canManage)
        #expect(!model.canSubmit)

        // Host flag false must also win over loaded flag true.
        host.loadedCrud = true
        host.crud = false
        await model.refreshAccess()
        #expect(model.mobileRoutineCrud == false)
        #expect(!model.canManage)
        #expect(!model.canSubmit)

        // Matching deep-link rule: nil host flag with loaded flag true preserves true; nil + nil stays closed.
        host.loadedCrud = true
        host.crud = nil
        await model.refreshAccess()
        #expect(model.mobileRoutineCrud == true)
        #expect(model.canManage)

        host.loadedCrud = nil
        host.crud = nil
        await model.refreshAccess()
        #expect(model.mobileRoutineCrud == nil)
        #expect(!model.canManage)
    }

    @Test func sharedCapabilityResolverTruthTableMatchesDeepLinkRule() {
        #expect(ScheduledTaskCapability.resolveMobileRoutineCrud(hostFlag: true, loadedFlag: false) == false)
        #expect(ScheduledTaskCapability.resolveMobileRoutineCrud(hostFlag: false, loadedFlag: true) == false)
        #expect(ScheduledTaskCapability.resolveMobileRoutineCrud(hostFlag: false, loadedFlag: false) == false)
        #expect(ScheduledTaskCapability.resolveMobileRoutineCrud(hostFlag: false, loadedFlag: nil) == false)
        #expect(ScheduledTaskCapability.resolveMobileRoutineCrud(hostFlag: nil, loadedFlag: false) == false)
        #expect(ScheduledTaskCapability.resolveMobileRoutineCrud(hostFlag: true, loadedFlag: true) == true)
        #expect(ScheduledTaskCapability.resolveMobileRoutineCrud(hostFlag: true, loadedFlag: nil) == true)
        #expect(ScheduledTaskCapability.resolveMobileRoutineCrud(hostFlag: nil, loadedFlag: true) == true)
        #expect(ScheduledTaskCapability.resolveMobileRoutineCrud(hostFlag: nil, loadedFlag: nil) == nil)
    }

    @Test func editorResolveModelResyncsDisconnectDuringInitialization() async {
        // 1. Handoff opened while the machine disconnected before the editor model appeared.
        let store = SettingsScheduledTaskEditorStore()
        let env = SettingsScheduledTaskEditorEnvironment(id: "studio", label: "Mac Studio", projects: projects, timeZone: "UTC")
        store.start(
            SettingsScheduledTaskEditorSession(
                environmentID: "studio",
                environmentLabel: "Mac Studio",
                task: sampleTask,
                projects: projects,
                timeZone: "UTC",
                mobileRoutineCrud: true,
                canWrite: true,
                availableEnvironments: [env]
            )
        )
        let offline = [SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .offline)]
        let handoffModel = await SettingsScheduledTaskEditorRouteHost.resolveModel(
            mode: .edit,
            store: store,
            client: PreviewGoatCoreClient(),
            machines: { offline }
        )
        #expect(handoffModel != nil)
        #expect(handoffModel?.isEnvironmentDisconnected == true)
        #expect(handoffModel?.environmentUnavailable == true)
        #expect(handoffModel?.canManage == false)
        #expect(handoffModel?.canSubmit == false)

        // 2. Deep-linked Create where the machine goes offline while resolveModel is awaiting the host.
        let online = [SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online)]
        var reads = 0
        let deepLinkModel = await SettingsScheduledTaskEditorRouteHost.resolveModel(
            mode: .create,
            store: SettingsScheduledTaskEditorStore(),
            client: PreviewGoatCoreClient(),
            machines: {
                reads += 1
                return reads == 1 ? online : offline
            }
        )
        #expect(deepLinkModel != nil)
        #expect(deepLinkModel?.isEnvironmentDisconnected == true)
        #expect(deepLinkModel?.environmentUnavailable == true)
        #expect(deepLinkModel?.canManage == false)
        #expect(deepLinkModel?.canSubmit == false)
    }

    @Test func editorRefreshAccessCannotReviveDisconnectedEnvironmentOrOverwriteNewerDisconnect() async {
        @MainActor final class RefreshGate {
            var shouldSuspend = false
            var continuation: CheckedContinuation<GoatScheduledTasksResult, any Error>?
        }
        let gate = RefreshGate()
        let env = SettingsScheduledTaskEditorEnvironment(id: "studio", label: "Mac Studio", projects: projects, timeZone: "UTC")
        let model = SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(
                environmentID: "studio",
                environmentLabel: "Mac Studio",
                task: sampleTask,
                projects: projects,
                timeZone: "UTC",
                mobileRoutineCrud: true,
                canWrite: true,
                availableEnvironments: [env]
            ),
            createTask: { _, _ in fatalError("Unexpected create") },
            updateTask: { _, _ in self.sampleTask },
            rotateWebhookSecret: { _, _ in fatalError("Unexpected rotate") },
            loadTasks: { _ in
                if gate.shouldSuspend {
                    return try await withCheckedThrowingContinuation { continuation in
                        gate.continuation = continuation
                    }
                }
                return GoatScheduledTasksResult(
                    tasks: [self.sampleTask],
                    projects: self.projects,
                    timeZone: "UTC",
                    canToggle: true,
                    canRunNow: true,
                    mobileRoutineCrud: true,
                    canWrite: true
                )
            },
            readRoutineCrud: { _ in true }
        )

        // A. A direct refreshAccess (e.g. editor .task after disconnect) must not mark a disconnected environment connected.
        model.handleDisconnect(environmentID: "studio")
        await model.refreshAccess()
        #expect(model.isEnvironmentDisconnected)
        #expect(model.environmentUnavailable)
        #expect(!model.canManage)
        #expect(!model.canSubmit)

        // B. Reconnect succeeds when online.
        await model.handleConnectionChange(environmentID: "studio", isConnected: true)
        #expect(!model.isEnvironmentDisconnected)
        #expect(model.canManage)

        // C. An in-flight refreshAccess cannot overwrite a newer disconnect.
        gate.shouldSuspend = true
        let inFlightRefresh = Task { await model.refreshAccess() }
        while gate.continuation == nil { await Task.yield() }
        model.handleDisconnect(environmentID: "studio")
        gate.continuation?.resume(returning: GoatScheduledTasksResult(
            tasks: [sampleTask],
            projects: projects,
            timeZone: "UTC",
            canToggle: true,
            canRunNow: true,
            mobileRoutineCrud: true,
            canWrite: true
        ))
        gate.continuation = nil
        await inFlightRefresh.value
        #expect(model.isEnvironmentDisconnected)
        #expect(model.environmentUnavailable)
        #expect(!model.canManage)
        #expect(!model.canSubmit)

        // D. An in-flight reconnect refresh cannot overwrite a newer disconnect either.
        let inFlightReconnect = Task { await model.handleConnectionChange(environmentID: "studio", isConnected: true) }
        while gate.continuation == nil { await Task.yield() }
        model.handleDisconnect(environmentID: "studio")
        gate.continuation?.resume(returning: GoatScheduledTasksResult(
            tasks: [sampleTask],
            projects: projects,
            timeZone: "UTC",
            canToggle: true,
            canRunNow: true,
            mobileRoutineCrud: true,
            canWrite: true
        ))
        gate.continuation = nil
        await inFlightReconnect.value
        #expect(model.isEnvironmentDisconnected)
        #expect(model.environmentUnavailable)
        #expect(!model.canManage)
        #expect(!model.canSubmit)
    }

    @Test func intervalValidationRejectsUnsafeLargeIntervalAndShowsIncompleteTaskAlert() async {
        // RN scheduledTaskDraft.ts:173-177 and scheduledTaskDraft.test.ts:112:
        // 150119987580 minutes * 60_000 exceeds Number.MAX_SAFE_INTEGER (9_007_199_254_740_991).
        var draft = SettingsScheduledTaskEditorDraft.create(environmentID: "studio", projectID: "p1")
        draft.scheduleMode = .interval
        draft.intervalMinutes = "150119987580"
        #expect(draft.buildSchedule() == nil)

        @MainActor final class CreateCounter { var count = 0 }
        let counter = CreateCounter()
        let env = SettingsScheduledTaskEditorEnvironment(id: "studio", label: "Mac Studio", projects: projects, timeZone: "UTC")
        let model = SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(
                environmentID: "studio",
                environmentLabel: "Mac Studio",
                task: nil,
                projects: projects,
                timeZone: "UTC",
                mobileRoutineCrud: true,
                canWrite: true,
                availableEnvironments: [env]
            ),
            createTask: { _, input in
                counter.count += 1
                return GoatScheduledTask(
                    id: "created",
                    projectID: input.projectID,
                    title: input.title,
                    prompt: input.prompt,
                    enabled: input.enabled,
                    schedule: input.schedule
                )
            },
            updateTask: { _, _ in fatalError("Unexpected update") },
            rotateWebhookSecret: { _, _ in fatalError("Unexpected rotate") }
        )
        model.draft.title = "Huge interval"
        model.draft.prompt = "Check status"
        model.draft.scheduleMode = .interval
        model.draft.intervalMinutes = "150119987580"
        #expect(model.isIntervalInvalid)

        await model.save {}
        #expect(counter.count == 0)
        #expect(model.alertError?.title == "Incomplete task")
        #expect(model.alertError?.message == "Add a name, prompt, project, and valid schedule.")

        // Huge finite Doubles that would overflow Int must return nil without crashing and show RN's validation alert.
        for huge in ["1e20", "1e308", "99999999999999999999", "Infinity", "2,5,0", "0,5", ""] {
            model.alertError = nil
            model.draft.intervalMinutes = huge
            #expect(model.draft.buildSchedule() == nil)
            #expect(model.isIntervalInvalid)
            await model.save {}
            #expect(counter.count == 0)
            #expect(model.alertError?.title == "Incomplete task")
        }

        // Largest whole-minute value whose milliseconds stay within Number.MAX_SAFE_INTEGER is accepted.
        model.alertError = nil
        model.draft.intervalMinutes = "150119987579"
        #expect(!model.isIntervalInvalid)
        #expect(model.draft.buildSchedule() == .interval(everyMilliseconds: 9_007_199_254_740_000))
    }
}
