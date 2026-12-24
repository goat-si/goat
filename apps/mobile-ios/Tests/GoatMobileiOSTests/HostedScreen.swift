#if os(iOS)
import SwiftUI
import UIKit

/// A view in a real window, with the sheets and covers it presents.
@MainActor
final class HostedScreen {
    let window: UIWindow
    let controller: UIViewController

    init(_ view: some View) {
        let frame = CGRect(x: 0, y: 0, width: 402, height: 874)
        // The package test target has no host app, so there may be no scene.
        if let scene = UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first {
            window = UIWindow(windowScene: scene)
            window.frame = frame
        } else {
            window = UIWindow(frame: frame)
        }
        controller = UIHostingController(rootView: view)
        window.rootViewController = controller
        window.makeKeyAndVisible()
    }

    func close() {
        window.rootViewController?.dismiss(animated: false)
        window.rootViewController = nil
        window.isHidden = true
    }

    /// The sheet or cover on top, or nil when nothing is presented.
    var presented: UIViewController? {
        var top = controller.presentedViewController
        while let next = top?.presentedViewController { top = next }
        return top
    }

    @discardableResult
    func wait(seconds: Double = 10, until isDone: () -> Bool) async -> Bool {
        let deadline = ContinuousClock.now.advanced(by: .seconds(seconds))
        while !isDone(), ContinuousClock.now < deadline {
            await withCheckedContinuation { turn in DispatchQueue.main.async { turn.resume() } }
            window.layoutIfNeeded()
            presented?.view.layoutIfNeeded()
        }
        return isDone()
    }

    static func views(in root: UIView) -> [UIView] { [root] + root.subviews.flatMap { views(in: $0) } }

    static func elements(in root: UIView) -> [NSObject] {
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
        visit(root, 0)
        return found
    }

    static func button(_ label: String, in root: UIView) -> NSObject? {
        elements(in: root).first { $0.accessibilityLabel == label && !$0.accessibilityTraits.contains(.notEnabled) }
    }
}
#endif
