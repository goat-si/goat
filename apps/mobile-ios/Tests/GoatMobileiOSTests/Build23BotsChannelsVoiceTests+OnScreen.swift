#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Build 23, lane 2: the bot chat and the call on a real screen, read and pressed the way VoiceOver does it.
extension Build23BotsChannelsVoiceTests {
    // MARK: - Show more (live QA 5)

    func testShowMoreIsReadAsAButton() async throws {
        let model = makeBotModel()
        let screen = Build23Screen(GoatBotBotReplyView(
            row: GoatBotChatRow(id: "long", kind: .bot, text: (1...40).map { "Line \($0) of the report" }.joined(separator: "\n\n"), createdAt: Date()),
            position: .single, maxWidth: 360, viewModel: model, botName: "GOAT", clock: model.clock
        ))
        defer { screen.close() }
        await screen.settle { !screen.elements.isEmpty }
        let more = try XCTUnwrap(screen.elements.first { $0.accessibilityValue == "Collapsed" })
        XCTAssertEqual(more.accessibilityLabel, "Show more")
        XCTAssertTrue(more.accessibilityTraits.contains(.button))
        XCTAssertTrue(more.accessibilityActivate())
        await screen.settle { screen.elements.contains { $0.accessibilityValue == "Expanded" } }
        XCTAssertEqual(screen.elements.first { $0.accessibilityValue == "Expanded" }?.accessibilityLabel, "Show less")
    }

    // MARK: - The moving face (live QA 6)

    func testAMovingFaceIsPlayedByCoreAnimationAndRestartsOnlyOnChange() throws {
        let view = BotFaceMotionUIView()
        let ink = CGColor(gray: 0, alpha: 1), eyes = CGColor(gray: 1, alpha: 1)
        func face(_ state: BotFaceMotionState) -> BotFaceMotionUIView.Face {
            .init(drawing: .goat(ink: .black), size: 40, ink: ink, eyes: eyes, motion: .motion(for: state, seed: "goat"))
        }
        view.show(face(.idle), scale: 2)
        let head = try XCTUnwrap(view.layer.sublayers?.first)
        XCTAssertNotNil(head.animation(forKey: "motion"))
        XCTAssertEqual(head.sublayers?.count, 2)
        XCTAssertTrue(head.sublayers?.allSatisfy { $0.animation(forKey: "motion")?.repeatCount == .infinity } == true)
        view.show(face(.idle), scale: 2)
        XCTAssertTrue(view.layer.sublayers?.first === head, "A redraw of the screen does not restart the loop")
        view.show(face(.working), scale: 2)
        XCTAssertFalse(view.layer.sublayers?.first === head)
        XCTAssertEqual(view.layer.sublayers?.count, 1)
    }

    // MARK: - The next call after a dropped one

    func testACallAfterADroppedOneStarts() async throws {
        let rig = Build23VoiceRig()
        rig.consent.accept(environmentID: "env-1")
        let store = rig.makeStore()
        let screen = Build23Screen(Color.clear.modifier(
            ThreadLiveVoicePresentationModifier(store: store, presenterID: UUID(), ownsLifecycle: false, onOpenThread: nil)
        ))
        defer { screen.close() }
        rig.refusesCalls = true
        store.openOrResume(target: rig.thread, computerName: "Studio", client: rig)
        await screen.settle { store.controller?.phase == .error }
        XCTAssertEqual(store.controller?.phase, .error)

        rig.refusesCalls = false
        store.openOrResume(target: rig.thread, computerName: "Studio", client: rig)
        await screen.settle { store.isConnected }
        XCTAssertTrue(store.isConnected, "The dropped call does not take the new one with it")
        XCTAssertEqual(store.activeTarget, rig.thread)
        await store.endAndDismiss()
    }
}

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
