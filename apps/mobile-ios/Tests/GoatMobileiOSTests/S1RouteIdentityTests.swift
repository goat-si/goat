import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#else
import AppKit
#endif

/// A pushed route replaced in place (the files inspector picking a second file over a focused `ThreadFile`,
/// RN `ThreadRouteScreen.tsx:715-729`) must draw the new route, not keep the first screen's state.
@MainActor
final class S1RouteIdentityTests: XCTestCase {
    @MainActor
    private final class Recorder {
        var appeared: [String] = []
    }

    /// A screen that keeps its route in `@State`, as `FileRouteScreen` keeps its view model.
    private struct StateProbe: View {
        @State private var path: String
        let recorder: Recorder

        init(path: String, recorder: Recorder) {
            _path = State(initialValue: path)
            self.recorder = recorder
        }

        var body: some View {
            Text(path).onAppear { recorder.appeared.append(path) }
        }
    }

    private struct Host: View {
        @Bindable var navigator: GoatNavigator

        var body: some View {
            NavigationStack(path: $navigator.path) {
                Text("root").goatRouteDestinations()
            }
            .environment(navigator)
        }
    }

    private func pump() {
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.4))
    }

    func testReplacingThePushedRouteDrawsTheNewRoutesScreen() throws {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: .none,
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
        let recorder = Recorder()
        navigator.registry.register(.threadFile) { route in
            if case .threadFile(_, let path, _) = route {
                StateProbe(path: path, recorder: recorder)
            }
        }
        let context = GoatFilesContext(environmentId: "mac-studio", threadId: "thr-1")
        navigator.path = [.threadFile(context, path: "Sources/App.swift")]

        #if canImport(UIKit)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 820, height: 1180))
        window.rootViewController = UIHostingController(rootView: Host(navigator: navigator))
        window.makeKeyAndVisible()
        #else
        let window = NSWindow(
            contentRect: CGRect(x: 0, y: 0, width: 820, height: 1180), styleMask: [.titled], backing: .buffered, defer: false
        )
        // The test owns the window; close() must not release it a second time.
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: Host(navigator: navigator))
        window.orderFront(nil)
        #endif
        defer {
            #if canImport(UIKit)
            window.isHidden = true
            #else
            window.close()
            #endif
        }
        pump()
        XCTAssertEqual(recorder.appeared.last, "Sources/App.swift")

        navigator.path[navigator.path.count - 1] = .threadFile(context, path: "README.md")
        pump()
        XCTAssertEqual(recorder.appeared.last, "README.md", "The replaced route draws its own screen state")
    }

    /// A screen that keeps a token in `@State` and records each line it is given.
    private struct LineProbe: View {
        @State private var token = UUID()
        let line: Int?
        let recorder: LineRecorder

        var body: some View {
            Text("\(line ?? 0)")
                .onAppear { recorder.seen.append(LineRecorder.Entry(token: token, line: line)) }
                .onChange(of: line) { _, line in recorder.seen.append(LineRecorder.Entry(token: token, line: line)) }
        }
    }

    @MainActor
    private final class LineRecorder {
        struct Entry: Equatable { let token: UUID; let line: Int? }
        var seen: [Entry] = []
    }

    /// The same file at another line scrolls the open file screen; RN keys only the source view by the line
    /// (`ThreadFilesRouteScreen.tsx:243,585-593`), so the screen and its loaded file stay.
    func testTheSameFileAtAnotherLineKeepsTheScreen() throws {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: .none,
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
        let recorder = LineRecorder()
        navigator.registry.register(.threadFile) { route in
            if case .threadFile(_, _, let line) = route {
                LineProbe(line: line, recorder: recorder)
            }
        }
        let context = GoatFilesContext(environmentId: "mac-studio", threadId: "thr-1")
        navigator.path = [.threadFile(context, path: "Sources/App.swift", line: 10)]
        let window = host(navigator)
        defer { close(window) }
        pump()
        let first = try XCTUnwrap(recorder.seen.last)
        XCTAssertEqual(first.line, 10)

        navigator.path[navigator.path.count - 1] = .threadFile(context, path: "Sources/App.swift", line: 42)
        pump()
        XCTAssertEqual(recorder.seen.last, LineRecorder.Entry(token: first.token, line: 42),
                       "The open screen takes the new line and keeps its state")
    }

    /// A screen under a pushed page keeps its state when the page is popped, as RN keeps the thread screen mounted
    /// under Files (keeper walk of #6685: a thread's scroll position came back at the newest turn after Files, Back).
    func testAScreenUnderAPushedPageKeepsItsStateAfterBack() throws {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: .none,
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
        let recorder = LineRecorder()
        navigator.registry.register(.threadFile) { route in
            if case .threadFile(_, _, let line) = route { LineProbe(line: line, recorder: recorder) }
        }
        navigator.registry.register(.threadFiles) { _ in Text("Files") }
        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-1")
        let context = GoatFilesContext(ref)
        navigator.path = [.threadFile(context, path: "Sources/App.swift", line: 7)]
        let window = host(navigator)
        defer { close(window) }
        pump()
        let first = try XCTUnwrap(recorder.seen.last)

        navigator.path.append(.threadFiles(context))
        pump()
        navigator.path.removeLast()
        pump()
        XCTAssertEqual(Set(recorder.seen.map(\.token)), [first.token], "Back shows the same screen, not a new one")
    }

    /// Keeper walk of #6685 (iPhone 17e): on a thread, scroll up, open Files, go Back, and the feed was at the newest
    /// turn again. Back re-ran the screen's load task, which reset the feed to loading and rebuilt it at the end. RN keeps
    /// the thread screen mounted under Files and loads it once.
    func testBackFromAPageOverAThreadDoesNotReloadIt() throws {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: .none,
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
        let thread = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        navigator.registry.register(.thread) { _ in ThreadDetailView(viewModel: thread) }
        navigator.registry.register(.threadFiles) { _ in Text("Files") }
        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")
        navigator.path = [.thread(.existing(ref))]
        let window = host(navigator)
        defer { close(window) }
        pump()
        pump()
        XCTAssertTrue(thread.isDetailLoaded)
        XCTAssertEqual(thread.explicitLoadGeneration, 1)

        navigator.path.append(.threadFiles(GoatFilesContext(ref)))
        pump()
        navigator.path.removeLast()
        pump()
        pump()
        XCTAssertEqual(thread.explicitLoadGeneration, 1, "Back does not run the thread's full load again")
        XCTAssertTrue(thread.isDetailLoaded)
    }

    /// P14B-01: the return to the thread refreshes it in place, through the screen's focus effects, and never as a load.
    /// UIKit's stack uncovers the thread the way a person's Back does; the AppKit stack does not, so this runs on iOS.
    func testBackFromAPageOverAThreadRefreshesItInPlace() throws {
        #if canImport(UIKit)
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: .none,
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
        let thread = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        navigator.registry.register(.thread) { _ in ThreadDetailView(viewModel: thread) }
        navigator.registry.register(.threadFiles) { _ in Text("Files") }
        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")
        navigator.path = [.thread(.existing(ref))]
        let window = host(navigator)
        defer { close(window) }
        pump()
        pump()
        XCTAssertTrue(thread.isDetailLoaded)
        let refreshesBefore = thread.silentRefreshGeneration

        navigator.path.append(.threadFiles(GoatFilesContext(ref)))
        pump()
        navigator.path.removeLast()
        pump()
        pump()
        XCTAssertGreaterThan(thread.silentRefreshGeneration, refreshesBefore, "the return refreshes the thread")
        XCTAssertEqual(thread.explicitLoadGeneration, 1)
        #else
        throw XCTSkip("Needs UIKit's navigation stack (iOS Simulator)")
        #endif
    }

    /// P14B-02: RN's `navigate` (React Navigation 7.5) updates the focused screen when it has the same name instead of
    /// pushing, so the open file opened again at another line takes its own place.
    func testOpeningAFileOverTheOpenFileTakesItsPlace() {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: .none,
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
        navigator.registry.register(.thread) { _ in Text("Thread") }
        navigator.registry.register(.threadFile) { _ in Text("File") }
        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-1")
        let context = GoatFilesContext(ref)
        navigator.path = [.thread(.existing(ref))]
        navigator.navigate(.threadFile(context, path: "Sources/App.swift", line: 7))
        XCTAssertEqual(navigator.path.count, 2, "from the thread the file is pushed")
        navigator.navigate(.threadFile(context, path: "Sources/App.swift", line: 40))
        XCTAssertEqual(navigator.path, [.thread(.existing(ref)), .threadFile(context, path: "Sources/App.swift", line: 40)])
    }

    #if canImport(UIKit)
    private func host(_ navigator: GoatNavigator) -> UIWindow {
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 820, height: 1180))
        window.rootViewController = UIHostingController(rootView: Host(navigator: navigator))
        window.makeKeyAndVisible()
        return window
    }

    private func close(_ window: UIWindow) { window.isHidden = true }
    #else
    private func host(_ navigator: GoatNavigator) -> NSWindow {
        let window = NSWindow(
            contentRect: CGRect(x: 0, y: 0, width: 820, height: 1180), styleMask: [.titled], backing: .buffered, defer: false
        )
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: Host(navigator: navigator))
        window.orderFront(nil)
        return window
    }

    private func close(_ window: NSWindow) { window.close() }
    #endif
}
