import XCTest
@testable import GoatMobileiOSCore

/// iOS parity pass 12 rows on the Threads tab.
@MainActor
final class ThreadsPassTwelveTests: XCTestCase {
    private typealias F = ThreadListFixtures

    private func rowIDs(_ layout: ThreadListLayout) -> [String] {
        layout.items.compactMap { item in
            if case .row(let row) = item { return row.id }
            return nil
        }
    }

    /// P12O2-07: a saved project key no listed project carries reads as all projects on the chip, in the empty state
    /// and in the list, as RN's `findHomeProjectScope` does (`HomeScreen.tsx:421-426,506`,
    /// `ThreadListFilters.tsx:320-322,404`). It never prints a piece of the key.
    func testAStaleProjectKeyReadsAsAllProjects() {
        let vm = F.viewModel()
        let threads = [F.thread("a", project: "goat"), F.thread("b", project: "pen-node")]
        let options = vm.projectOptions(from: threads)
        for stale in ["mac-studio:p1", "mac-studio:0b9a3f1e-7c2d-4e8a-9f10-2b3c4d5e6f70", "old-name"] {
            vm.selectProject(stale)
            XCTAssertNil(vm.selectedProjectLabel(in: options), stale)
            XCTAssertEqual(Set(rowIDs(vm.layout(threads: threads, selectedThreadID: nil))), ["a", "b"], stale)
        }
        vm.selectProject("goat")
        XCTAssertEqual(vm.selectedProjectLabel(in: options), "goat")
        XCTAssertEqual(rowIDs(vm.layout(threads: threads, selectedThreadID: nil)), ["a"])
    }

    /// P12O1-07: RN's Priority menu always lists both actions and disables the one that cannot run
    /// (`thread-list-v2-priority-header.tsx:75-88`).
    func testThePriorityMenuListsBothActionsAndDisablesTheIdleOne() {
        typealias Entry = ThreadListPriorityMenu.Entry
        XCTAssertEqual(ThreadListPriorityMenu.entries(canMarkAllRead: false, canClearRead: false, locale: Locale(identifier: "en")), [
            Entry(id: "mark-all-read", title: "Mark all as read", systemImage: "envelope.open", disabled: true),
            Entry(id: "clear-read", title: "Clear read threads", systemImage: "checkmark", disabled: true),
        ])
        XCTAssertEqual(ThreadListPriorityMenu.entries(canMarkAllRead: true, canClearRead: true).map(\.disabled), [false, false])
    }
}

