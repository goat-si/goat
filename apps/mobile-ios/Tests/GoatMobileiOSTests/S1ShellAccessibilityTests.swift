import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// What VoiceOver can reach in the workspace shell: the dock on every tab and the account popover's rows.
/// Walks the UIKit accessibility tree of the hosted shell the way VoiceOver does, including the rule that a
/// modal element hides its siblings. Runs on the iOS Simulator; SwiftPM on macOS skips it.
@MainActor
final class S1ShellAccessibilityTests: XCTestCase {
    private static let dockLabels = ["Bots", "Threads", "Library"]

    /// The preview client is what `-goat-preview-demo` runs on, where the gap was seen.
    private func workspace() async -> WorkspaceViewModel {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { _ in })
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        await workspace.refresh()
        for item in AccountMenuItem.allCases {
            navigator.registry.register(item.routeName) { _ in EmptyView() }
        }
        return workspace
    }

    func testDockIsReachableOnEveryTab() async throws {
        #if canImport(UIKit)
        // One shell, visited tab by tab like a person would, so retained slots pile up behind the active one.
        let model = await workspace()
        let host = try host(WorkspaceShellView(viewModel: model))
        for tab in WorkspaceTab.allCases + WorkspaceTab.allCases.reversed() {
            model.selectedTab = tab
            let labels = reachableLabels(host)
            for dock in Self.dockLabels {
                XCTAssertTrue(labels.contains(dock), "\(tab.title): dock item \(dock) is not reachable. Reachable: \(labels)")
            }
            XCTAssertTrue(labels.contains { $0.hasPrefix("Inbox") }, "\(tab.title): dock Inbox is not reachable. Reachable: \(labels)")
        }
        #else
        throw XCTSkip("Needs UIKit accessibility (iOS Simulator)")
        #endif
    }

    func testAccountPopoverRowsAreReachable() async throws {
        #if canImport(UIKit)
        let model = await workspace()
        model.selectedTab = .threads
        model.presentAccountMenu()
        let labels = reachableLabels(try host(WorkspaceShellView(viewModel: model)))
        // "Close" is the dimmed area around the card.
        for row in ["Account", "Paired hosts", "Pull requests", "Media Studio", "Usage", "Settings", "Pair a computer", "Close"] {
            XCTAssertTrue(labels.contains(row), "Popover item \(row) is not reachable. Reachable: \(labels)")
        }
        XCTAssertFalse(labels.contains("Bots"), "The popover is modal: the dock behind it must not be reachable")
        #else
        throw XCTSkip("Needs UIKit accessibility (iOS Simulator)")
        #endif
    }

    /// RN marks the dock row `tablist` and each slot `tab` (`WorkspaceMuseDock.tsx:217-245`); VoiceOver reads a
    /// tab bar from the `.tabBar` trait on the container that holds the tabs.
    func testDockTabsSitInATabBarContainer() async throws {
        #if canImport(UIKit)
        let model = await workspace()
        let host = try host(WorkspaceShellView(viewModel: model))
        for tab in WorkspaceTab.allCases {
            model.selectedTab = tab
            _ = reachableLabels(host)
            var tabBars: [[String]] = []
            collectTabBars(host.view as Any, into: &tabBars, depth: 0)
            let dockBar = tabBars.first { labels in
                Self.dockLabels.allSatisfy(labels.contains) && labels.contains { $0.hasPrefix("Inbox") }
            }
            XCTAssertNotNil(dockBar, "\(tab.title): no tab-bar container holds the dock tabs. Tab bars: \(tabBars)")
        }
        #else
        throw XCTSkip("Needs UIKit accessibility (iOS Simulator)")
        #endif
    }

    #if canImport(UIKit)
    private var windows: [UIWindow] = []
    #endif

    /// Keeper walk of #6721: each dock tab was announced more than once (its icon and its text as tabs of their own),
    /// icon names leaked as labels ("Align Left", "Grid View") and Bots was listed twice. RN has one `tab` per slot with
    /// its name as the label and the selected state on it (`WorkspaceMuseDock.tsx:224-262`).
    func testEachDockTabIsOneElementWithRNsLabel() async throws {
        #if canImport(UIKit)
        let model = await workspace()
        let host = try host(WorkspaceShellView(viewModel: model))
        for tab in WorkspaceTab.allCases {
            model.selectedTab = tab
            _ = reachableLabels(host)
            let elements = try XCTUnwrap(tabBarElements(host.view as Any), "\(tab.title): no tab bar")
            let labels = elements.map(\.label)
            XCTAssertEqual(elements.count, 4, "\(tab.title): one element per tab. Elements: \(labels)")
            XCTAssertEqual(labels.map { $0.components(separatedBy: ",")[0] }, ["Bots", "Threads", "Inbox", "Library"],
                           "\(tab.title): RN's tab names only. Elements: \(labels)")
            let selected = elements.filter { $0.traits.contains(.selected) }.map(\.label)
            XCTAssertEqual(selected.count, 1, "\(tab.title): exactly one selected tab. Selected: \(selected)")
            XCTAssertTrue(selected.first?.hasPrefix(tab.title) ?? false, "\(tab.title): the selected tab is \(selected)")
            XCTAssertFalse(elements.contains { $0.traits.contains(.image) }, "\(tab.title): no image in the tab bar")
        }
        #else
        throw XCTSkip("Needs UIKit accessibility (iOS Simulator)")
        #endif
    }

    #if canImport(UIKit)

    private struct TabElement {
        let label: String
        let traits: UIAccessibilityTraits
    }

    /// Every accessibility element inside the first tab-bar container, labelled or not, and the elements nested in
    /// them: an accessibility snapshot (Phone Use, XCTest) lists an element's children too, which is how the keeper saw
    /// each tab's icon and text as tabs of their own.
    private func tabBarElements(_ node: Any, depth: Int = 0) -> [TabElement]? {
        guard depth < 80, let object = node as? NSObject else { return nil }
        if object.accessibilityElementsHidden { return nil }
        if let view = object as? UIView, view.isHidden || view.alpha < 0.01 { return nil }
        if !object.isAccessibilityElement, object.accessibilityTraits.contains(.tabBar) {
            var elements: [TabElement] = []
            collectElements(object, into: &elements, depth: depth)
            return elements
        }
        if object.isAccessibilityElement { return nil }
        for child in accessibilityChildren(of: object) {
            if let found = tabBarElements(child, depth: depth + 1) { return found }
        }
        return nil
    }

    private func collectElements(_ node: Any, into elements: inout [TabElement], depth: Int) {
        guard depth < 80, let object = node as? NSObject else { return }
        if object.accessibilityElementsHidden { return }
        if let view = object as? UIView, view.isHidden || view.alpha < 0.01 { return }
        if object.isAccessibilityElement {
            elements.append(TabElement(label: object.accessibilityLabel ?? "", traits: object.accessibilityTraits))
        }
        // UIKit's automation tree (`automationElements`) is what UI tests and Phone Use read; it also lists the text and
        // image nodes inside an element.
        let children = object.automationElements.flatMap { $0.isEmpty ? nil : $0 } ?? accessibilityChildren(of: object)
        for child in children {
            collectElements(child, into: &elements, depth: depth + 1)
        }
    }

    /// SwiftUI builds its accessibility tree only while an assistive technology is on. Turn application
    /// accessibility on for the test process, as accessibility snapshot tools do.
    private static let enableAccessibility: Void = {
        guard let handle = dlopen("/usr/lib/libAccessibility.dylib", RTLD_NOW),
              let symbol = dlsym(handle, "_AXSApplicationAccessibilitySetEnabled") else { return }
        typealias SetEnabled = @convention(c) (Bool) -> Void
        unsafeBitCast(symbol, to: SetEnabled.self)(true)
    }()

    override func setUp() async throws {
        try await super.setUp()
        _ = Self.enableAccessibility
    }

    override func tearDown() async throws {
        for window in windows { window.isHidden = true }
        windows = []
        try await super.tearDown()
    }

    private func host<V: View>(_ view: V) throws -> UIViewController {
        let palette = GoatColorPalette.resolved(for: .light)
        let controller = UIHostingController(rootView: view.environment(\.goatPalette, palette))
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 393, height: 852))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        windows.append(window)
        controller.view.layoutIfNeeded()
        return controller
    }

    private func reachableLabels(_ controller: UIViewController) -> [String] {
        // Let SwiftUI finish layout and the snapshot-driven body before reading the tree.
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.6))
        controller.view.layoutIfNeeded()
        var labels: [String] = []
        if let root = controller.view {
            collect(root, into: &labels, depth: 0)
        }
        return labels
    }

    /// Every container with the tab-bar trait, with the labels VoiceOver reaches inside it.
    private func collectTabBars(_ node: Any, into tabBars: inout [[String]], depth: Int) {
        guard depth < 80, let object = node as? NSObject else { return }
        if object.accessibilityElementsHidden { return }
        if let view = object as? UIView, view.isHidden || view.alpha < 0.01 { return }
        if object.isAccessibilityElement { return }
        if object.accessibilityTraits.contains(.tabBar) {
            var labels: [String] = []
            collect(object, into: &labels, depth: depth)
            tabBars.append(labels)
            return
        }
        for child in accessibilityChildren(of: object) {
            collectTabBars(child, into: &tabBars, depth: depth + 1)
        }
    }

    private func accessibilityChildren(of object: NSObject) -> [Any] {
        if let elements = object.accessibilityElements, !elements.isEmpty { return elements }
        let count = object.accessibilityElementCount()
        if count != NSNotFound, count > 0 {
            return (0..<count).compactMap { object.accessibilityElement(at: $0) }
        }
        return (object as? UIView)?.subviews ?? []
    }

    /// VoiceOver order: an element contributes its label; a container contributes its children. When one child
    /// of a container is modal, its siblings are not reachable.
    private func collect(_ node: Any, into labels: inout [String], depth: Int) {
        guard depth < 80, let object = node as? NSObject else { return }
        if object.accessibilityElementsHidden { return }
        if let view = object as? UIView, view.isHidden || view.alpha < 0.01 { return }
        if object.isAccessibilityElement {
            if let label = object.accessibilityLabel, !label.isEmpty { labels.append(label) }
            return
        }
        var children: [Any] = []
        if let elements = object.accessibilityElements, !elements.isEmpty {
            children = elements
        } else {
            let count = object.accessibilityElementCount()
            if count != NSNotFound, count > 0 {
                children = (0..<count).compactMap { object.accessibilityElement(at: $0) }
            } else if let view = object as? UIView {
                children = view.subviews
            }
        }
        if let modal = children.last(where: { ($0 as? NSObject)?.accessibilityViewIsModal == true }) {
            children = [modal]
        }
        for child in children {
            collect(child, into: &labels, depth: depth + 1)
        }
    }
    #endif
}
