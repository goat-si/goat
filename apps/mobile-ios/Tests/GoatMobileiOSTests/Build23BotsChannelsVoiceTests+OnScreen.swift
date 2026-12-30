#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// A window with one screen of the app.
@MainActor
final class Build23Screen {
    let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 393, height: 852))

    /// SwiftUI builds its accessibility tree only while an assistive technology is on.
    private static let accessibility: Void = {
        guard let library = dlopen("/usr/lib/libAccessibility.dylib", RTLD_NOW),
              let symbol = dlsym(library, "_AXSApplicationAccessibilitySetEnabled") else { return }
        typealias SetEnabled = @convention(c) (Bool) -> Void
        unsafeBitCast(symbol, to: SetEnabled.self)(true)
    }()

    init(_ view: some View) {
        _ = Self.accessibility
        window.rootViewController = UIHostingController(
            rootView: view.environment(\.goatPalette, .light).environment(\.locale, Locale(identifier: "en"))
        )
        window.makeKeyAndVisible()
    }

    func close() {
        window.isHidden = true
        window.rootViewController = nil
    }

    /// Turns the main queue so SwiftUI delivers its updates, until the screen shows what was asked for or 10 s passed.
    func settle(until condition: () -> Bool) async {
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while !condition(), ContinuousClock.now < deadline {
            await withCheckedContinuation { turn in DispatchQueue.main.async { turn.resume() } }
            window.layoutIfNeeded()
        }
    }

    var elements: [NSObject] {
        var found: [NSObject] = []
        func visit(_ object: NSObject, _ depth: Int) {
            guard depth < 80, !object.accessibilityElementsHidden else { return }
            if let view = object as? UIView, view.isHidden || view.alpha < 0.01 { return }
            if object.isAccessibilityElement { found.append(object); return }
            let count = object.accessibilityElementCount()
            let counted = count == NSNotFound ? [] : (0..<max(0, count)).compactMap { object.accessibilityElement(at: $0) }
            let children = [object.accessibilityElements ?? [], object.automationElements ?? [], counted, (object as? UIView)?.subviews ?? []]
                .first { !$0.isEmpty } ?? []
            for case let child as NSObject in children { visit(child, depth + 1) }
        }
        visit(window, 0)
        return found
    }
}
#endif
