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
}
