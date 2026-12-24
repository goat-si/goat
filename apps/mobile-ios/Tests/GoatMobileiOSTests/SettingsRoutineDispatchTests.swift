import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("I04 scheduled task dispatch")
struct SettingsRoutineDispatchTests {
    private let a = SettingsScheduledTasksTarget(id: "a", label: "Studio")
    private let b = SettingsScheduledTasksTarget(id: "b", label: "Mini")
    private let task = GoatScheduledTask(id: "saved", projectID: "p", title: "Daily", prompt: "Check",
                                         enabled: true, schedule: .interval(everyMilliseconds: 900000))
    private var result: GoatScheduledTasksResult {
        .init(tasks: [task], projects: [.init(id: "p", title: "Project")], timeZone: "UTC",
              canToggle: true, canRunNow: true, mobileRoutineCrud: true, canWrite: true)
    }
    private var machines: [SettingsMachineRecord] {
        [a, b].map { .init(id: $0.id, label: $0.label, status: .online) }
    }
    private var session: SettingsScheduledTaskEditorSession {
        .init(environmentID: a.id, environmentLabel: a.label, projects: result.projects,
              availableEnvironments: [a,b].map {
                .init(id: $0.id, label: $0.label, projects: result.projects, timeZone: "UTC")
              })
    }

    @Test func switchingMachinesRevokesTheOldGrantImmediately() async {
        var writes = [String]()
        let model = SettingsScheduledTaskEditorModel(session: session, createTask: { id, _ in
            writes.append(id)
            return task
        }, updateTask: { _, _ in task }, rotateWebhookSecret: { _, _ in fatalError() }, loadTasks: { _ in result })
        model.draft.title = "Daily"
        model.draft.prompt = "Check"
        await model.syncConnectionStates(machines)
        model.selectEnvironment(b.id)
        #expect(!model.canWrite && !model.canSubmit)
        #expect(model.mobileRoutineCrud == nil)
        await model.save {}
        #expect(writes.isEmpty)
        await model.refreshAccess()
        #expect(model.canSubmit)
        model.selectEnvironment(a.id)
        await model.syncConnectionStates([machines[0]])
        model.selectEnvironment(b.id)
        await model.refreshAccess()
        #expect(!model.canSubmit)
        await model.save {}
        #expect(writes.isEmpty)
    }

    @Test func allHostsLoseGrantsBeforeFirstReadAndRefreshIndependently() async throws {
        @MainActor final class Reads {
            var held = false
            var gates = [String: CheckedContinuation<Void, Never>]()
        }
        let reads = Reads()
        let model = SettingsScheduledTasksModel(targets: [a, b], hasAvailableTargets: true, load: { id in
            if reads.held { await withCheckedContinuation { reads.gates[id] = $0 } }
            return result
        }, setEnabled: { _, _, _ in }, runNow: { _, _ in })
        await model.refresh(a)
        await model.refresh(b)
        model.requestDelete(target: b, task: task)
        reads.held = true
        let refresh = Task { await model.syncConnectionStates(machines) }
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while reads.gates.count < 2 && ContinuousClock.now < deadline { await Task.yield() }
        #expect(!model.canManage(a) && !model.canManage(b))
        #expect(model.pendingDelete == nil)
        #expect(reads.gates.count == 2)
        reads.held = false
        reads.gates.removeValue(forKey: b.id)?.resume()
        let ready = ContinuousClock.now.advanced(by: .seconds(10))
        while !model.canManage(b) && ContinuousClock.now < ready { await Task.yield() }
        #expect(model.canManage(b) && !model.canManage(a))
        model.handleDisconnect(environmentID: a.id)
        reads.gates.removeValue(forKey: a.id)?.resume()
        await refresh.value
        #expect(!model.canManage(a))
    }

    @Test func dismissalAfterPressDoesNotLoseConfirmedDelete() async throws {
        var deletes = [String]()
        let model = SettingsScheduledTasksModel(targets: [a], hasAvailableTargets: true, load: { _ in result },
            setEnabled: { _, _, _ in }, runNow: { _, _ in }, deleteTask: { id, task in deletes.append(id + task) })
        await model.refresh(a)
        model.requestDelete(target: a, task: task)
        let displayed = try #require(model.pendingDelete)
        let action = try #require(model.startDelete(displayed))
        #expect(model.startDelete(displayed) == nil)
        model.cancelDelete()
        await action.value
        #expect(deletes == ["asaved"])
    }

    @Test func mismatchedPolicyRetriesAgainstCreatedIDAndSavedFormCannotSubmitTwice() async {
        var creates = 0
        var updates = [GoatScheduledTaskUpdateInput]()
        var dismissals = 0
        let model = SettingsScheduledTaskEditorModel(session: session, createTask: { _, input in
            creates += 1
            return GoatScheduledTask(id: "server-id", projectID: input.projectID, title: input.title, prompt: input.prompt,
                enabled: input.enabled, schedule: input.schedule, notificationPolicy: "all_runs")
        }, updateTask: { _, input in
            updates.append(input)
            var saved = task
            saved.notificationPolicy = "failed_runs_only"
            return saved
        }, rotateWebhookSecret: { _, _ in fatalError() })
        model.draft.title = "Daily"
        model.draft.prompt = "Check"
        model.draft.notificationPolicy = "failed_runs_only"
        await model.save { dismissals += 1 }
        #expect(model.baselineTask?.id == "server-id")
        #expect(model.alertError?.title == "Unsupported environment")
        #expect(!model.didSave && model.hasChanges && dismissals == 0)
        model.alertError = nil
        await model.save { dismissals += 1 }
        await model.save { dismissals += 1 }
        #expect(creates == 1)
        #expect(updates == [.init(id: "server-id", notificationPolicy: "failed_runs_only")])
        #expect(dismissals == 1 && model.didSave && !model.canSubmit)
    }
}

extension SettingsRoutineDispatchTests {
    @Test func registeredListRoutesToEditorsAndRechecksMembershipAtDispatch() async throws {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        let navigator = workspace.navigator
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        await workspace.refresh()
        let listRoute = try #require(GoatRoute.settingsPageRoute(.settingsScheduledTasks))
        #expect(navigator.navigate(listRoute))
        #expect(navigator.registry.view(for: listRoute) != nil)
        @MainActor final class Fleet { var records: [SettingsMachineRecord] = [] }
        let fleet = Fleet()
        fleet.records = (workspace.snapshot?.machines ?? []).map { SettingsMachineRecord(hubMachine: .init(summary: $0)) }
        let context = SettingsPageContext(client: workspace.client, preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .preview, machines: { fleet.records }, hostedByNavigator: true,
            canOpenExternal: { GoatRouteName(rawValue: $0.rawValue).map { navigator.canOpen($0) } ?? false },
            scope: SettingsScopeStore())
        let store = SettingsScheduledTaskEditorStore()
        let list = SettingsPageDestinations.scheduledTasksModel(context,
            scope: { .resolve(machines: context.machines(), selection: context.scope.selection) },
            editorStore: store, onOpen: { GoatAppDestinations.openSettingsRoute($0, in: navigator) })
        await list.refreshAll(list.targets)
        let target = try #require(list.targets.first)
        let first = try #require(list.visibleTasks(target).first)
        list.startEditTask(target: target, task: first)
        let edit = try #require(navigator.path.last)
        #expect(edit.name == .settingsScheduledTaskEdit)
        #expect(navigator.registry.view(for: edit) != nil)
        let editing = await SettingsScheduledTaskEditorRouteHost.resolveModel(
            mode: .edit, store: store, client: workspace.client, machines: context.machines)
        #expect(editing?.baselineTask?.id == first.id)
        navigator.goBack()
        list.startNewTask()
        let create = try #require(navigator.path.last)
        #expect(create.name == .settingsScheduledTaskNew)
        #expect(navigator.registry.view(for: create) != nil)
        let resolved = await SettingsScheduledTaskEditorRouteHost.resolveModel(
            mode: .create, store: store, client: workspace.client, machines: context.machines)
        let editor = try #require(resolved)
        await editor.refreshAccess()
        editor.draft.title = "Check"
        editor.draft.prompt = "Review"
        let save = try #require(editor.startSave { Issue.record("Removed machine must not save") })
        #expect(editor.startSave {} == nil)
        list.requestDelete(target: target, task: first)
        let confirmation = try #require(list.pendingDelete)
        let deletion = try #require(list.startDelete(confirmation))
        fleet.records.removeAll { $0.id == target.id }
        await save.value
        await deletion.value
        #expect(!editor.canSubmit && !list.canManage(target))
        let remaining = try await client.loadScheduledTasks(environmentID: target.id)
        #expect(remaining.tasks == list.visibleTasks(target))
        #expect(remaining.tasks.contains(first))
        #expect(!remaining.tasks.contains { $0.title == "Check" })
    }
}
