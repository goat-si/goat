#if os(iOS)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// The list by project between the filter row and the floating dock, measured on the real shell.
@MainActor
final class ThreadsListEdgesTests: XCTestCase {
    /// Scrolled to its end, the last row of the list stands above everything that floats over it.
    func testTheLastRowOfTheProjectsScrollsAboveTheDock() async throws {
        guard UIDevice.current.userInterfaceIdiom == .phone else { throw XCTSkip("iPhone only") }
        let store = MainListFillCoreTests.Store()
        for index in 0..<3 { store.add(project: "p\(index)", count: 24, from: index * 30) }
        let host = try await LaunchedHost.connect()
        await host.emit(["type": "projects", "projects": (0..<3).map { ["id": "p\($0)", "title": "Project \($0)", "workspaceRoot": "/w/p\($0)"] }])
        await store.hello(host)
        try await store.serve(host)
        let suite = "ThreadsListEdgesTests.\(UUID().uuidString)", defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let workspace = WorkspaceViewModel(client: host.client, identity: .preview, fleetUI: FleetUIStore(defaults: defaults))
        let viewModel = ThreadsViewModel(preferences: ThreadListPreferencesStore(defaults: defaults), tabFilter: ThreadsTabFilterStore())
        workspace.threadsListModel = viewModel
        viewModel.byProject = true
        await workspace.refresh()
        workspace.navigator.selectTab(.threads)
        let screen = HostedScreen(WorkspaceShellView(viewModel: workspace).environment(\.locale, Locale(identifier: "en")).environment(\.scenePhase, .active))
        defer { screen.close() }

        func list() -> UICollectionView? {
            HostedScreen.views(in: screen.window).compactMap { $0 as? UICollectionView }.max { $0.contentSize.height < $1.contentSize.height }
        }
        func lastRow(of list: UICollectionView) -> UICollectionViewCell? {
            list.visibleCells.filter { $0.frame.height > 20 }.max { $0.frame.maxY < $1.frame.maxY }
        }
        let isListed = await screen.wait { list().map { $0.contentSize.height > $0.bounds.height + 100 } == true }
        XCTAssertTrue(isListed, "the list is longer than the screen: \(list().map { "\($0.contentSize) in \($0.bounds)" } ?? "none")")
        let scroll = try XCTUnwrap(list())
        let isAtTheEnd = await screen.wait {
            let end = scroll.contentSize.height - scroll.bounds.height + scroll.adjustedContentInset.bottom
            scroll.setContentOffset(CGPoint(x: 0, y: end), animated: false)
            scroll.layoutIfNeeded()
            return lastRow(of: scroll).map { $0.frame.maxY >= scroll.contentSize.height - 40 } == true
        }
        XCTAssertTrue(isAtTheEnd)
        let row = try XCTUnwrap(lastRow(of: scroll)), bottom = row.convert(row.bounds, to: nil).maxY
        let listed = Set(HostedScreen.elements(in: scroll).map(ObjectIdentifier.init))
        let floating = HostedScreen.elements(in: screen.window).filter {
            !listed.contains(ObjectIdentifier($0)) && $0.accessibilityFrame.minY > screen.window.bounds.height * 0.6 && $0.accessibilityFrame.height > 1
        }
        XCTAssertGreaterThanOrEqual(floating.count, 4, "the dock is there: \(floating.map { $0.accessibilityLabel ?? "" })")
        let top = try XCTUnwrap(floating.map(\.accessibilityFrame.minY).min())
        print("EDGES last row ends at \(bottom), dock begins at \(top), window \(screen.window.bounds.height)")
        XCTAssertLessThanOrEqual(bottom, top + 0.5, "the last row is clear of the dock")
    }

    /// The chips scroll in the room that the button leaves. It stays whole at the right edge, whatever the chips say.
    func testTheFilterRowKeepsItsButtonAtTheRightEdge() async throws {
        for (language, width) in [("en", 320), ("en", 402), ("ko", 320), ("ko", 402), ("de", 375)] as [(String, CGFloat)] {
            GoatL10n.setActiveLocale(Locale(identifier: language))
            defer { GoatL10n.setActiveLocale(Locale(identifier: "en")) }
            let row = ThreadsFilterRow(
                machines: [], selectedMachineName: nil, needsYouCount: 2, terminalsCount: 12, showsTerminalsChip: true, terminalsSelected: false,
                projects: [], selectedProject: nil, selectedProjectLabel: nil, showsReset: true, onMachines: {}, onToggleTerminals: {},
                onSelectProject: { _ in }, onReset: {}, sort: .constant(.lastActivity), byProject: .constant(true)
            )
            let screen = HostedScreen(VStack { row.frame(width: width); Spacer() }.environment(\.locale, Locale(identifier: language)))
            defer { screen.close() }
            func chips() -> UIScrollView? { HostedScreen.views(in: screen.window).compactMap { $0 as? UIScrollView }.first { $0.contentSize.width > 100 } }
            let isShown = await screen.wait { chips() != nil }
            XCTAssertTrue(isShown)
            let strip = try XCTUnwrap(chips()), frame = strip.convert(strip.bounds, to: nil), left = (402 - width) / 2
            let inside = Set(HostedScreen.elements(in: strip).map(ObjectIdentifier.init))
            let button = try XCTUnwrap(HostedScreen.elements(in: screen.window).first { !inside.contains(ObjectIdentifier($0)) && $0.accessibilityValue?.isEmpty == false })
            let place = button.accessibilityFrame
            print("EDGES \(language) \(width): chips \(frame.minX)-\(frame.maxX) of \(strip.contentSize.width), button \(place.minX)-\(place.maxX)")
            XCTAssertLessThanOrEqual(frame.maxX, place.minX + 0.5, "\(language) \(width): the chips end where the button begins")
            XCTAssertLessThanOrEqual(place.maxX, left + width + 0.5, "\(language) \(width): the button is whole")
            XCTAssertGreaterThanOrEqual(place.width, 43.5)
        }
    }
}
#endif
