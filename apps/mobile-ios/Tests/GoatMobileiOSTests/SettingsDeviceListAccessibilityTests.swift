import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// P15C-06: RN SettingsChoiceRow passes `selected` to its pressable (HostNotificationSettingsSection.tsx:189,226,238),
/// so VoiceOver reads the chosen row as selected. Hosts the real Settings list and reads the accessibility tree.
@MainActor
final class SettingsDeviceListAccessibilityTests: XCTestCase {
    #if canImport(UIKit)
    private func elements(in object: NSObject, depth: Int = 0) -> [NSObject] {
        guard depth < 40 else { return [] }
        var found: [NSObject] = []
        if object.isAccessibilityElement { found.append(object) }
        if let children = object.accessibilityElements as? [NSObject] {
            for child in children { found += elements(in: child, depth: depth + 1) }
        } else if let view = object as? UIView {
            for child in view.subviews { found += elements(in: child, depth: depth + 1) }
        }
        return found
    }

    private func element(labelled label: String, in view: UIView) -> NSObject? {
        let deadline = Date().addingTimeInterval(10)
        while Date() < deadline {
            view.layoutIfNeeded()
            if let match = elements(in: view).first(where: { ($0.accessibilityLabel ?? "").hasPrefix(label) }) { return match }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        }
        return nil
    }

    func testTheChosenRowIsSelectedForVoiceOver() throws {
        let list = SettingsDeviceList(sections: [SettingsDeviceSection(id: "agents", title: "Alerts from agents", rows: [
            SettingsDeviceRow(id: "all", title: "All agents", kind: .choice(selected: true)),
            SettingsDeviceRow(id: "mine", title: "Only my agents", kind: .choice(selected: false)),
        ])], perform: { _ in })
        let controller = UIHostingController(rootView: list)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 402, height: 900))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        let chosen = try XCTUnwrap(element(labelled: "All agents", in: controller.view), "the chosen row is not in the accessibility tree")
        let other = try XCTUnwrap(element(labelled: "Only my agents", in: controller.view), "the other row is not in the accessibility tree")
        XCTAssertTrue(chosen.accessibilityTraits.contains(.selected), "the chosen row must read as selected")
        XCTAssertFalse(other.accessibilityTraits.contains(.selected))
        XCTAssertTrue(chosen.accessibilityTraits.contains(.button))
        window.isHidden = true
    }
    #else
    func testTheChosenRowIsSelectedForVoiceOver() throws {
        throw XCTSkip("Hosting the List needs UIKit (run on an iOS Simulator)")
    }
    #endif
}
