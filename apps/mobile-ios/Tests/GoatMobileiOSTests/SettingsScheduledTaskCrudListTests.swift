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

    @Test func flagNilOrFalseShowsOperationalViewAndHidesNew() async {
        for flag: Bool? in [nil, false] {
            let model = SettingsScheduledTasksModel(
                targets: [target],
                hasAvailableTargets: true,
                load: { _ in
                    GoatScheduledTasksResult(
                        tasks: [sampleTask],
                        timeZone: "UTC",
                        canToggle: true,
                        canRunNow: true,
                        mobileRoutineCrud: flag,
                        canWrite: true
                    )
                },
                setEnabled: { _, _, _ in },
                runNow: { _, _ in }
            )
            await model.refresh(target)
            #expect(!model.isCrudMode(target))
            #expect(!model.canCreate)
            #expect(!model.canEditRow(target))
            #expect(!model.canDeleteRow(target))
            #expect(model.sectionFooter(target) == "Create, edit, or delete routines on desktop.")
        }
    }

    @Test func flagTrueAndWritableShowsNewAndEnablesEditAndDelete() async {
        var opened: [SettingsRouteRequest] = []
        let model = SettingsScheduledTasksModel(
            targets: [target],
            hasAvailableTargets: true,
            load: { _ in
                GoatScheduledTasksResult(
                    tasks: [sampleTask],
                    projects: [GoatScheduledTaskProject(id: "project", title: "GOAT 2")],
                    timeZone: "UTC",
                    canToggle: true,
                    canRunNow: true,
                    mobileRoutineCrud: true,
                    canWrite: true
                )
            },
            setEnabled: { _, _, _ in },
            runNow: { _, _ in },
            onOpen: { opened.append($0) }
        )
        await model.refresh(target)
        #expect(model.isCrudMode(target))
        #expect(model.canCreate)
        #expect(model.canEditRow(target))
        #expect(model.canDeleteRow(target))
        #expect(model.sectionFooter(target) == nil)

        model.startNewTask()
        model.startEditTask(target: target, task: sampleTask)
        #expect(opened.map(\.name) == [.settingsScheduledTaskNew, .settingsScheduledTaskEdit])
    }

    @Test func flagTrueWithoutSettingsWriteShowsFooterAndDisablesEditDeleteAndNew() async {
        var opened: [SettingsRouteRequest] = []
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
                    canWrite: false
                )
            },
            setEnabled: { _, _, _ in },
            runNow: { _, _ in },
            onOpen: { opened.append($0) }
        )
        await model.refresh(target)
        #expect(model.isCrudMode(target))
        #expect(!model.canCreate)
        #expect(!model.canEditRow(target))
        #expect(!model.canDeleteRow(target))
        #expect(model.sectionFooter(target) == "Settings write permission is required on this device.")

        model.startNewTask()
        model.startEditTask(target: target, task: sampleTask)
        #expect(opened.isEmpty)
    }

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

    @Test func newAndEditRoutesAreRegisteredAndGatedByCanOpenWhileModelAndBranchStayUnported() {
        #expect(SettingsRouteName.settingsScheduledTaskNew.rawValue == "SettingsScheduledTaskNew")
        #expect(SettingsRouteName.settingsScheduledTaskNew.title == "New scheduled task")
        #expect(SettingsRouteName.settingsScheduledTaskNew.linkingPath == "settings/scheduled-tasks/new")
        #expect(SettingsRouteName.settingsScheduledTaskNew.presentation == .card)
        #expect(SettingsRouteName.settingsScheduledTaskNew.owner == .page)

        #expect(SettingsRouteName.settingsScheduledTaskEdit.rawValue == "SettingsScheduledTaskEdit")
        #expect(SettingsRouteName.settingsScheduledTaskEdit.title == "Edit scheduled task")
        #expect(SettingsRouteName.settingsScheduledTaskEdit.linkingPath == nil)
        #expect(SettingsRouteName.settingsScheduledTaskEdit.presentation == .card)
        #expect(SettingsRouteName.settingsScheduledTaskEdit.owner == .page)

        #expect(SettingsRouteName.settingsScheduledTaskModel.owner == .unreachableOnGoat2)

        let context = SettingsPageContext(
            client: PreviewGoatCoreClient(),
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .preview,
            machines: { [] }
        )
        let destinations = SettingsPageDestinations.live(context)
        #expect(destinations.canOpen(.settingsScheduledTasks))
        #expect(destinations.canOpen(.settingsScheduledTaskNew))
        #expect(destinations.canOpen(.settingsScheduledTaskEdit))
        #expect(!destinations.canOpen(.settingsScheduledTaskModel))

        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        #expect(workspace.navigator.canOpen(.settingsScheduledTasks))
        #expect(workspace.navigator.canOpen(.settingsScheduledTaskNew))
        #expect(workspace.navigator.canOpen(.settingsScheduledTaskEdit))
        #expect(!workspace.navigator.canOpen(.settingsScheduledTaskBranch))
        #expect(!workspace.navigator.canOpen(.settingsScheduledTaskModel))
    }

    @Test func controlsHideWhenEditorRoutesCannotOpen() async {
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
            canOpen: { _ in false }
        )
        await model.refresh(target)
        #expect(model.isCrudMode(target))
        #expect(!model.canCreate)
        #expect(!model.canEditRow(target))
        #expect(model.canDeleteRow(target))
    }

    @MainActor private final class HostAccessBox {
        var crud: Bool? = true
        var canWrite = true
        var deleteCalls = 0
    }

    @Test func disconnectFallsBackToOperationalViewWithoutDeniedFlashAndReconnectReReadsCapability() async {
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
                    mobileRoutineCrud: nil,
                    canWrite: host.canWrite
                )
            },
            readRoutineCrud: { _ in host.crud },
            setEnabled: { _, _, _ in },
            runNow: { _, _ in }
        )
        await model.refresh(target)
        #expect(model.isCrudMode(target))
        #expect(model.canCreate)
        #expect(model.canDeleteRow(target))
        #expect(model.sectionFooter(target) == nil)

        // Disconnect drops immediately to the operational view without flashing the settings:write denied footer.
        model.handleDisconnect(environmentID: target.id)
        #expect(!model.isCrudMode(target))
        #expect(!model.canCreate)
        #expect(!model.canEditRow(target))
        #expect(!model.canDeleteRow(target))
        #expect(model.sectionFooter(target) == "Create, edit, or delete routines on desktop.")

        // Reconnect re-reads capability; if host no longer advertises mobileRoutineCrud, stay operational.
        host.crud = false
        await model.handleConnectionChange(environmentID: target.id, isConnected: true)
        #expect(!model.isCrudMode(target))
        #expect(model.sectionFooter(target) == "Create, edit, or delete routines on desktop.")

        // Reconnect with flag true and narrowed write grant enters read-only CRUD with Edit/Delete disabled.
        host.crud = true
        host.canWrite = false
        await model.handleConnectionChange(environmentID: target.id, isConnected: true)
        #expect(model.isCrudMode(target))
        #expect(!model.canCreate)
        #expect(!model.canEditRow(target))
        #expect(!model.canDeleteRow(target))
        #expect(model.sectionFooter(target) == "Settings write permission is required on this device.")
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

    @Test func crudRowIsolatesEditButtonFromOverflowMenuInListRow() throws {
        // Verify the extracted CRUD row isolates the row-text Edit button (.buttonStyle(.settingsRowAction))
        // from the trailing overflow Menu (.menuStyle(.button) + .buttonStyle(.borderless), matching
        // ThreadListSectionViews.swift:85-86) so SwiftUI List never binds the Menu to the full row.
        let pageURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/SettingsSuite/ScheduledTasks/SettingsScheduledTasksPage.swift")
        let source = try String(contentsOf: pageURL, encoding: .utf8)
        let menuRange = try #require(source.range(of: "Menu {"))
        let menuSnippet = String(source[menuRange.lowerBound...].prefix(1600))
        #expect(source.contains("struct SettingsScheduledTaskCrudRow"))
        #expect(menuSnippet.contains(".menuStyle(.button)"))
        #expect(menuSnippet.contains(".buttonStyle(.borderless)"))
    }
}
