import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// The Git action toast is reachable by VoiceOver on the thread screen reached from the Threads list, as RN's toast is
/// (keeper walk of #6719 on M3-A: the toast was on screen but not in the accessibility tree). Walks the hosted
/// thread screen's UIKit accessibility tree as VoiceOver does (S1ShellAccessibilityTests). Runs on the iOS Simulator;
/// SwiftPM on macOS skips it.
@MainActor
final class ThreadGitToastAccessibilityTests: XCTestCase {
    private let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")

    override func tearDown() async throws {
        ThreadGitActionFeedbackStore.shared.dismiss(for: ref)
        #if canImport(UIKit)
        for window in windows { window.isHidden = true }
        windows = []
        #endif
        try await super.tearDown()
    }

    func testTheToastTextAndOpenPRAreReachableOnTheThreadScreen() async throws {
        #if canImport(UIKit)
        _ = Self.enableAccessibility
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { _ in })
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        await workspace.refresh()
        let screen = ThreadDetailView(
            viewModel: workspace.detailViewModel(for: ref.threadId, machineID: ref.environmentId),
            destinations: workspace.threadChromeDestinations(for: ref)
        )
        let host = try host(NavigationStack { screen })
        _ = reachableLabels(host, settle: 2.0)

        let store = ThreadGitActionFeedbackStore.shared
        let token = store.beginRunning(label: "Creating pull request", for: ref)
        let running = reachableLabels(host, settle: 0.6)
        XCTAssertTrue(running.contains { $0.hasPrefix("Creating pull request") }, "Running toast is not reachable. Reachable: \(running)")

        store.recordSuccess(title: "Pull request created", prUrl: "https://github.com/goat-si/goat/pull/6599", for: ref, actionToken: token)
        let finished = reachableLabels(host, settle: 0.6)
        XCTAssertTrue(finished.contains("Pull request created"), "Finished toast is not reachable. Reachable: \(finished)")
        XCTAssertTrue(finished.contains("Open PR"), "Open PR is not reachable. Reachable: \(finished)")

        store.recordFailure(title: "Push failed", description: "Remote rejected", for: ref)
        let failed = reachableLabels(host, settle: 0.6)
        XCTAssertTrue(failed.contains { $0.hasPrefix("Push failed") }, "Failure toast is not reachable. Reachable: \(failed)")
        XCTAssertTrue(failed.contains("Dismiss message"), "Close is not reachable. Reachable: \(failed)")
        #else
        throw XCTSkip("Needs UIKit accessibility (iOS Simulator)")
        #endif
    }

    /// Keeper walk on #6702's head: the find bar was missing from Phone Use's tree over a scrolled feed. VoiceOver reaches
    /// its controls. This walk cannot read SwiftUI text inputs (the composer's field is missing from it too), so the
    /// field itself is checked on the device, not here.
    func testTheFindBarControlsAreReachableOverTheFeed() async throws {
        #if canImport(UIKit)
        _ = Self.enableAccessibility
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { _ in })
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        await workspace.refresh()
        let model = workspace.detailViewModel(for: ref.threadId, machineID: ref.environmentId)
        let chrome = ThreadChromeViewModel(threadID: ref.threadId, client: model.client)
        chrome.openFind(messages: [])
        let screen = ThreadDetailView(viewModel: model, destinations: workspace.threadChromeDestinations(for: ref), chrome: chrome)
        let host = try host(NavigationStack { screen })
        let labels = reachableLabels(host, settle: 2.5)
        for label in ["Previous match", "Next match", "Close find"] {
            XCTAssertTrue(labels.contains(label), "\(label) is not reachable. Reachable: \(labels)")
        }
        #else
        throw XCTSkip("Needs UIKit accessibility (iOS Simulator)")
        #endif
    }

    /// P17D-02: RN focuses the find field when the bar opens (`ConversationFindBar.tsx:161` autoFocus, and
    /// `:120-123` again on every open). Both ways the bar appears: opened before the screen is shown, and opened over a
    /// screen already on display (Thread actions > Find in thread).
    func testTheFindFieldTakesFocusWhenTheBarOpens() async throws {
        #if canImport(UIKit)
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { _ in })
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        await workspace.refresh()
        let model = workspace.detailViewModel(for: ref.threadId, machineID: ref.environmentId)
        let chrome = ThreadChromeViewModel(threadID: ref.threadId, client: model.client)
        let screen = ThreadDetailView(viewModel: model, destinations: workspace.threadChromeDestinations(for: ref), chrome: chrome)
        let host = try host(NavigationStack { screen })
        settle(2.0)
        XCTAssertNil(focusedTextField(in: host.view), "Nothing should hold focus before Find opens")

        chrome.openFind(messages: [])
        settle(1.0)
        XCTAssertEqual(focusedTextField(in: host.view)?.placeholder, "Find in thread", "Opening Find must focus its field")

        chrome.closeFind()
        settle(0.6)
        let reopened = ThreadChromeViewModel(threadID: ref.threadId, client: model.client)
        reopened.openFind(messages: [])
        let openScreen = ThreadDetailView(viewModel: model, destinations: workspace.threadChromeDestinations(for: ref), chrome: reopened)
        let openHost = try self.host(NavigationStack { openScreen })
        settle(2.0)
        XCTAssertEqual(focusedTextField(in: openHost.view)?.placeholder, "Find in thread", "A bar shown already open must focus its field")
        #else
        throw XCTSkip("Needs UIKit (iOS Simulator)")
        #endif
    }

    /// P18B-08: RN selects the query when the field takes focus (`ConversationFindBar.tsx:162` selectTextOnFocus), so
    /// reopening Find over a previous query lets the next keystroke replace it.
    func testReopeningFindSelectsThePreviousQuery() async throws {
        #if canImport(UIKit)
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { _ in })
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        await workspace.refresh()
        let model = workspace.detailViewModel(for: ref.threadId, machineID: ref.environmentId)
        let chrome = ThreadChromeViewModel(threadID: ref.threadId, client: model.client)
        chrome.openFind(messages: [])
        let screen = ThreadDetailView(viewModel: model, destinations: workspace.threadChromeDestinations(for: ref), chrome: chrome)
        let host = try host(NavigationStack { screen })
        settle(1.5)
        chrome.findViewModel?.query = "Keychain"
        settle(0.6)
        let field = try XCTUnwrap(focusedTextField(in: host.view), "Find should hold focus after opening")
        field.resignFirstResponder()
        settle(0.6)

        chrome.openFind(messages: [])
        settle(1.0)
        let refocused = try XCTUnwrap(focusedTextField(in: host.view), "Reopening Find must focus its field")
        XCTAssertEqual(refocused.text, "Keychain")
        let selection = try XCTUnwrap(refocused.selectedTextRange)
        XCTAssertEqual(refocused.offset(from: refocused.beginningOfDocument, to: selection.start), 0, "The query is not selected")
        XCTAssertEqual(refocused.offset(from: refocused.beginningOfDocument, to: selection.end), 8, "The query is not selected")
        #else
        throw XCTSkip("Needs UIKit (iOS Simulator)")
        #endif
    }

    #if canImport(UIKit)
    private var windows: [UIWindow] = []

    private func settle(_ seconds: TimeInterval) {
        RunLoop.main.run(until: Date(timeIntervalSinceNow: seconds))
    }

    private func focusedTextField(in view: UIView?) -> UITextField? {
        guard let view else { return nil }
        if let field = view as? UITextField, field.isFirstResponder { return field }
        for child in view.subviews {
            if let found = focusedTextField(in: child) { return found }
        }
        return nil
    }

    /// SwiftUI builds its accessibility tree only while an assistive technology is on.
    private static let enableAccessibility: Void = {
        guard let handle = dlopen("/usr/lib/libAccessibility.dylib", RTLD_NOW),
              let symbol = dlsym(handle, "_AXSApplicationAccessibilitySetEnabled") else { return }
        typealias SetEnabled = @convention(c) (Bool) -> Void
        unsafeBitCast(symbol, to: SetEnabled.self)(true)
    }()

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

    private func reachableLabels(_ controller: UIViewController, settle: TimeInterval) -> [String] {
        RunLoop.main.run(until: Date(timeIntervalSinceNow: settle))
        controller.view.layoutIfNeeded()
        var labels: [String] = []
        if let root = controller.view { collect(root, into: &labels, depth: 0) }
        return labels
    }

    private func collect(_ node: Any, into labels: inout [String], depth: Int) {
        guard depth < 80, let object = node as? NSObject else { return }
        if object.accessibilityElementsHidden { return }
        if let view = object as? UIView, view.isHidden || view.alpha < 0.01 { return }
        if object.isAccessibilityElement {
            if let label = object.accessibilityLabel, !label.isEmpty {
                labels.append(label)
            } else if let field = object as? UITextField, let placeholder = field.placeholder, !placeholder.isEmpty {
                // A text field VoiceOver reads by its placeholder when it has no label.
                labels.append(placeholder)
            }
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
        for child in children { collect(child, into: &labels, depth: depth + 1) }
    }
    #endif
}
