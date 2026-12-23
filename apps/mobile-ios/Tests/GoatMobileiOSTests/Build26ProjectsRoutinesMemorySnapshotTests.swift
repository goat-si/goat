import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Opt-in screenshots of the build 26 lane I6 screens in both palettes; follows SettingsProviderAccountsSnapshotTests.
@MainActor
final class Build26ProjectsRoutinesMemorySnapshotTests: XCTestCase {
    #if canImport(UIKit)
    private struct Projects: SettingsProjectEditing {
        let record: SettingsProjectRecord
        func loadRecords(environmentID: String) async throws -> [SettingsProjectRecord] { [record] }
        func save(environmentID: String, projectID: String, patch: SettingsProjectPatch) async throws -> SettingsProjectRecord { record }
        func models(environmentID: String) async -> [ComposerModelOption] {
            [("claude-opus-5-6", "Claude Opus 5.6", "Claude", "claude"), ("gpt-6-sol", "GPT-6 Sol", "Codex", "codex")].map {
                ComposerModelOption(id: $0.0, displayName: $0.1, providerLabel: $0.2, providerInstanceID: $0.3, supportsReasoningEffort: false)
            }
        }
    }

    private struct Version: SettingsMachineVersionReading {
        func goatVersion(environmentID: String) async throws -> String? { "2.0.1-nightly.7" }
    }

    private final class Machines: SettingsMachinesClienting {
        let record: SettingsMachineRecord
        init(_ record: SettingsMachineRecord) { self.record = record }
        func loadMachines() async throws -> [SettingsMachineRecord] { [record] }
        func removeMachine(id: String) async throws {}
        func reconnectMachine(id: String) async throws -> SettingsMachineRecord { record }
    }

    private func write(_ name: String, height: CGFloat = 1500, _ view: some View) throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        for scheme in [ColorScheme.light, .dark] {
            let palette = GoatColorPalette.resolved(for: scheme)
            let size = CGSize(width: 402, height: height)
            let controller = UIHostingController(rootView: view.environment(\.goatPalette, palette).tint(palette.primary.color))
            let window = UIWindow(frame: CGRect(origin: .zero, size: size))
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            window.rootViewController = controller
            window.makeKeyAndVisible()
            controller.view.frame = window.bounds
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.8))
            controller.view.layoutIfNeeded()
            let format = UIGraphicsImageRendererFormat()
            format.scale = 2
            format.opaque = true
            let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
                _ = controller.view.drawHierarchy(in: CGRect(origin: .zero, size: size), afterScreenUpdates: true)
            }
            try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent("b26-i6-\(name)-\(scheme == .dark ? "dark" : "light").png"))
            window.isHidden = true
        }
    }

    func testProjectScreens() async throws {
        let client = PreviewGoatCoreClient()
        let store = SettingsScopeStore()
        store.selection.selectProject("repo:github.com/goat-si/goat")
        let plain = SettingsProjectOverviewModel(client: client, scopeStore: store)
        await plain.refresh()
        let member = try XCTUnwrap(plain.selectedMembers.first)
        let connected = Set(plain.selectedMembers.map(\.environmentID))
        store.selection.toggleEnvironment(member.environmentID, connected: Array(connected), known: Array(connected))
        var setup = SettingsProjectScriptRecord(id: "setup", name: "Set up", command: "pnpm install")
        setup.icon = "configure"
        setup.runOnWorktreeCreate = true
        let record = SettingsProjectRecord(
            projectID: member.projectID, title: member.title, workspaceRoot: member.workspaceRoot,
            defaultModel: SettingsProjectModelSelection(instanceID: "claude", model: "claude-opus-5-6"), threadEnvMode: .worktree, autoPull: true,
            icon: .monogram(text: "GO", color: "teal"), scripts: [setup],
            memberRoots: [
                SettingsProjectMemberRoot(id: "goat", path: member.workspaceRoot, label: "goat", isGit: true, isPrimary: true),
                SettingsProjectMemberRoot(id: "docs", path: "/Users/dev/work/docs", label: "docs", isGit: true),
            ]
        )
        let editing = SettingsProjectEditingModel(service: Projects(record: record))
        let model = SettingsProjectOverviewModel(client: client, scopeStore: store, editing: editing)
        await model.refresh()
        await editing.load(model.editableMembers)
        XCTAssertFalse(model.editableMembers.isEmpty)
        let menu = SettingsPageScopeSource(store: store, machines: { [] }, projectGroups: { model.selectableProjectGroups })
        try write("project", height: 2000, NavigationStack { SettingsProjectOverviewPage(model: model, scopeMenu: menu) })
        let shown = try XCTUnwrap(model.editableMembers.first)
        try write("project-icon", height: 800, SettingsProjectIconSheet(model: editing, members: [shown], title: "GOAT"))
        try write("project-action", height: 1000, SettingsProjectScriptSheet(model: editing, member: shown, script: setup))
        try write("project-model", height: 800, SettingsProjectModelSheet(model: editing, member: shown))
        let environment = try XCTUnwrap(model.environment(for: shown.environmentID))
        try write("project-folder", height: 800, SettingsProjectFolderSheet(model: editing, member: shown, environment: environment, purpose: .addMember))
    }

    func testRoutineScreens() async throws {
        let target = SettingsScheduledTasksTarget(id: "studio", label: "Mac Studio")
        let project = GoatScheduledTaskProject(id: "p", title: "GOAT")
        let result = GoatScheduledTasksResult(
            tasks: [
                GoatScheduledTask(
                    id: "a", projectID: "p", title: "Morning report", enabled: true, schedule: .interval(everyMilliseconds: 3_600_000), threadID: "thr-ops",
                    lastRunStatus: "completed", lastRun: GoatScheduledTaskRun(status: "completed", dispatchStatus: "dispatched", threadID: "thr-run")
                ),
                GoatScheduledTask(
                    id: "b", projectID: "p", title: "Review new pull requests", enabled: true, schedule: .webhook,
                    appEvent: GoatScheduledTaskAppEvent(provider: "github", eventType: "pull_request")
                ),
            ],
            projects: [project], timeZone: "Asia/Seoul", canToggle: true, canRunNow: true, mobileRoutineCrud: true, canWrite: true,
            bots: [GoatScheduledTaskBot(threadID: "thr-main", name: "GOAT"), GoatScheduledTaskBot(threadID: "thr-ops", name: "Ops")],
            conversations: [GoatScheduledTaskConversation(id: "thr-a", title: "Release", projectID: "p")]
        )
        let list = SettingsScheduledTasksModel(targets: [target], hasAvailableTargets: true, load: { _ in result }, setEnabled: { _, _, _ in }, runNow: { _, _ in })
        await list.refresh(target)
        try write("routines", height: 600, NavigationStack { SettingsScheduledTasksPage(model: list) })
        for task in [nil, result.tasks[0]] {
            let editor = SettingsScheduledTaskEditorModel(
                session: SettingsScheduledTaskEditorSession(
                    environmentID: "studio", environmentLabel: "Mac Studio", task: task, projects: [project], timeZone: "Asia/Seoul",
                    mobileRoutineCrud: true, canWrite: true, bots: result.bots, conversations: result.conversations
                ),
                createTask: { _, _ in result.tasks[0] }, updateTask: { _, _ in result.tasks[0] },
                rotateWebhookSecret: { _, _ in GoatScheduledTaskWebhookRotationResult(task: result.tasks[0], secretAlreadyRevealed: true) }
            )
            if task == nil { editor.selectThreadMode(.sameConversation) }
            try write(task == nil ? "routine-new" : "routine-edit", height: 1300, NavigationStack { SettingsScheduledTaskEditorPage(model: editor) })
        }
    }

    func testMemoryAndMachineScreens() async throws {
        var actions = SettingsMemoryV2Actions()
        actions.onReadFileText = { _ in SettingsMemoryFileText(kind: "l1", content: "", revision: "") }
        actions.onSaveFileText = { _, _, _, _ in .saved }
        let memory = SettingsMemoryV2ViewModel(environmentID: "studio", snapshot: Build26ProjectsRoutinesMemoryTests.memorySnapshot([]), actions: actions)
        try write("memory", height: 1100, NavigationStack { List { SettingsMemoryOverviewTab(model: memory) }.listStyle(.insetGrouped) })
        try write("memory-new-page", height: 600, SettingsMemoryNewPageSheet(exists: { _ in false }, onCreate: { _ in }))

        var record = SettingsMachineRecord(id: "studio", label: "Mac Studio", hostAddress: "studio.local:4040", status: .online)
        record.directConnection = SettingsDirectConnectionInfo(symbol: "wifi", title: "Direct", detail: "Same network", activePathLabel: "LAN")
        let (client, _) = await Build23SchedMemSettingsTests.makeLiveClient(envID: "studio")
        let machine = SettingsMachineDetailViewModel(environmentID: "studio", client: Machines(record), providerClient: client, versionService: Version())
        await machine.load()
        try write("machine", height: 1500, NavigationStack { SettingsMachineDetailPage(model: machine) })
    }
    #endif
}
