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
}
