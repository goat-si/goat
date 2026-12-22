import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 25 lane I2. The Settings tests flip the real Settings page model and read the list the tab draws.
@MainActor
final class Build25ThreadListInboxTests: XCTestCase {
    private typealias F = ThreadListFixtures

    // MARK: TH-01 project grouping

    private static let repositoryProjects = [
        NewTaskProjectOption(id: "p-a", environmentId: "mac-studio", title: "goat", workspaceRoot: "/dev/goat",
                             repositoryIdentity: "github.com/goat-si/goat"),
        NewTaskProjectOption(id: "p-b", environmentId: "mbp", title: "goat", workspaceRoot: "/work/goat",
                             repositoryIdentity: "github.com/goat-si/goat"),
    ]

    private func projectThread(_ id: String, machine: String, project: String, root: String) -> ThreadSummary {
        ThreadSummary(id: "\(machine)::\(id)", title: id, projectName: project, machineName: machine, previewText: "",
                      runState: .idle, unreadCount: 0, isPinned: false, machineID: machine, projectID: project,
                      projectTitle: "goat", projectWorkspaceRoot: root)
    }

    func testTH01_ProjectGroupingSettingChangesTheProjectsAndTheFilteredList() throws {
        let vm = F.viewModel()
        vm.setProjectRepositoryCatalog(ThreadProjectRepositoryCatalog(projects: Self.repositoryProjects))
        let threads = [
            projectThread("one", machine: "mac-studio", project: "p-a", root: "/dev/goat"),
            projectThread("two", machine: "mbp", project: "p-b", root: "/work/goat"),
        ]
        let page = SettingsProjectGroupingPageModel(preferences: vm.appPreferences)

        page.select("repository")
        XCTAssertEqual(vm.projectOptions(from: threads).count, 1)
        vm.selectProject(try XCTUnwrap(vm.projectOptions(from: threads).first?.key))
        XCTAssertEqual(Set(vm.layout(threads: threads, selectedThreadID: nil).rows.map(\.id)), Set(threads.map(\.id)))

        page.select("separate")
        let separate = vm.projectOptions(from: threads)
        XCTAssertEqual(separate.count, 2, "Keep separate shows every workspace as its own project")
        vm.selectProject(try XCTUnwrap(separate.first { $0.memberProjectKeys.contains(threads[0].projectKey) }?.key))
        XCTAssertEqual(vm.layout(threads: threads, selectedThreadID: nil).rows.map(\.id), [threads[0].id])

        page.select("repository")
        XCTAssertEqual(vm.projectOptions(from: threads).count, 1, "switching back groups them again")
    }

    // MARK: TH-02 working section

    func testTH02_WorkingSectionToggleMovesWorkingThreadsOutOfTheirSection() async {
        let vm = F.viewModel()
        // The preview host reports this thread as working.
        let threads = [F.thread("thr-page2-push"), F.thread("idle")]
        await vm.loadLifecycle(threads: threads, client: PreviewGoatCoreClient())
        let page = SettingsThreadBehaviorPageModel(preferences: vm.appPreferences)

        XCTAssertEqual(vm.layout(threads: threads, selectedThreadID: nil).workingCount, 1)
        page.workingSection = false
        let off = vm.layout(threads: threads, selectedThreadID: nil)
        XCTAssertEqual(off.workingCount, 0, "the Working header is gone")
        XCTAssertEqual(Set(off.rows.map(\.id)), ["thr-page2-push", "idle"], "its threads are listed with the others")
        page.workingSection = true
        XCTAssertEqual(vm.layout(threads: threads, selectedThreadID: nil).workingCount, 1)
    }
}
