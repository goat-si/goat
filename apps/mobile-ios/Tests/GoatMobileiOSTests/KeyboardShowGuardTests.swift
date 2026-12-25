#if os(iOS)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Once the keyboard has been used, UIKit posts a keyboard show on every turn of the phone, also while the keyboard is down.
/// The screens that react to a show must not take that one for a keyboard. The frames are those of WorkspaceKeyboardStateTests.
@MainActor
final class KeyboardShowGuardTests: XCTestCase {
    private var screen: HostedScreen?
    private var lastKeyboardNotification = ContinuousClock.now

    override func setUp() async throws {
        for name in [
            UIResponder.keyboardWillShowNotification, UIResponder.keyboardDidShowNotification,
            UIResponder.keyboardWillHideNotification, UIResponder.keyboardDidHideNotification,
        ] {
            NotificationCenter.default.addObserver(self, selector: #selector(keyboardMoved), name: name, object: nil)
        }
    }

    @objc private func keyboardMoved() { lastKeyboardNotification = .now }

    override func tearDown() async throws {
        NotificationCenter.default.removeObserver(self)
        if let scene = screen?.window.windowScene, scene.effectiveGeometry.interfaceOrientation.isLandscape { await turn(to: .portrait) }
        screen?.close()
        screen = nil
    }

    // MARK: - Recorded shows without a keyboard (these run without a host app)

    func testATurnLeavesTheTerminalWithoutItsKeyBar() async throws {
        let shown = try await openTerminal()
        for (name, frame) in Self.showsWithoutAKeyboard {
            postShow(frame)
            await expectKeyBar(false, in: shown, name)
        }
    }

    func testTheFaceDoesNotLookDownWhenThePhoneTurns() async throws {
        let (shown, cues) = openFace()
        await settle(shown)
        cues.expectView()
        for (name, frame) in Self.showsWithoutAKeyboard {
            postShow(frame)
            XCTAssertEqual(cues.waiting, 0, "the face looks down, \(name)")
        }
    }

    /// With a hardware keyboard the answer keeps the focus while the phone turns.
    func testATurnDoesNotMoveTheCardOfAFocusedAnswer() async throws {
        let scrolls = Scrolls()
        let shown = try await openQuestion(scrolls)
        try focusAField(in: shown)
        await shown.wait { scrolls.count > 0 }
        XCTAssertGreaterThan(scrolls.count, 0, "the focus itself brings the answer into view")
        await waitForQuiet(shown)

        scrolls.count = 0
        for (name, frame) in Self.showsWithoutAKeyboard where name != Self.oldFrameAtTheBottom {
            postShow(frame)
            XCTAssertEqual(scrolls.count, 0, "the card moves, \(name)")
        }
    }

    // MARK: - The real keyboard and real turns (these need the test bundle in a host app, which gives a scene)

    func testRealTurnsLeaveTheTerminalsKeyBarWithTheKeyboard() async throws {
        try requireScene()
        let shown = try await openTerminal()
        // UIKit posts its shows without a keyboard until the phone turns with the keyboard up, so these turns come first.
        for orientation in [UIInterfaceOrientationMask.landscapeRight, .portrait, .landscapeRight, .portrait] {
            await turn(to: orientation)
            await expectKeyBar(false, in: shown, "turned with the keyboard down, landscape \(orientation == .landscapeRight)")
        }
        let field = try XCTUnwrap(HostedScreen.views(in: shown.window).first { $0 is GhosttyTerminalInputField }, "the terminal's input")
        await waitForTheKeyboard { field.becomeFirstResponder() }
        await expectKeyBar(true, in: shown, "typing in portrait")
        await turn(to: .landscapeRight)
        await expectKeyBar(true, in: shown, "typing in landscape")
        await turn(to: .portrait)
        await expectKeyBar(true, in: shown, "typing back in portrait")
        field.resignFirstResponder()
        await expectKeyBar(false, in: shown, "done typing")
    }

    func testTheFaceLooksDownForARealKeyboardOnly() async throws {
        try requireScene()
        let (shown, cues) = openFace()
        await settle(shown)
        cues.expectView()
        await waitForTheKeyboard { try? focusAField(in: shown) }
        XCTAssertGreaterThan(cues.waiting, 0, "the face looks at what the person is about to write")
        shown.window.endEditing(true)
        await waitForQuiet(shown)
        cues.expectView()
        await turn(to: .landscapeRight)
        await turn(to: .portrait)
        XCTAssertEqual(cues.waiting, 0, "the face looks down when the phone turns")
    }

    func testARealKeyboardBringsTheFocusedAnswerIntoView() async throws {
        try requireScene()
        let scrolls = Scrolls()
        let shown = try await openQuestion(scrolls)
        await waitForTheKeyboard { try? focusAField(in: shown) }
        await waitForQuiet(shown)
        XCTAssertGreaterThan(scrolls.count, 1, "once for the focus, and again when the keyboard covers the answer")
    }

    // MARK: - Terminal

    private func openTerminal() async throws -> HostedScreen {
        let model = TerminalViewModel(
            threadID: "preview", client: PreviewGoatCoreClient(), environmentID: "preview", target: .existing(terminalId: "preview-terminal")
        )
        await model.loadRoute()
        XCTAssertNotNil(model.activeSession, "the preview terminal loaded")
        let shown = show(NavigationStack { TerminalView(viewModel: model) })
        // With a scene the terminal takes the focus as it opens.
        await waitForQuiet(shown)
        shown.window.endEditing(true)
        await waitForQuiet(shown)
        await expectKeyBar(false, in: shown, "opened, with the keyboard down")
        return shown
    }

    /// The key bar stands in the place of the button that brings the keyboard.
    private func expectKeyBar(_ isExpected: Bool, in shown: HostedScreen, _ moment: String, line: UInt = #line) async {
        func has(_ key: TerminalL10n.Key) -> Bool {
            HostedScreen.button(TerminalL10n.string(key, locale: Locale(identifier: "en")), in: shown.window) != nil
        }
        await settle(shown)
        await shown.wait { has(.showKeyboard) != isExpected }
        XCTAssertEqual(has(.showKeyboard), !isExpected, "the button that brings the keyboard, \(moment)", line: line)
        XCTAssertEqual(has(.dismissKeyboard), isExpected, "the key bar, \(moment)", line: line)
    }

    // MARK: - Bot face and question card

    /// Without a moving face the cues wait in the model, where they can be counted.
    private func openFace() -> (HostedScreen, BotFaceCues) {
        let model = GoatBotFullViewModel(service: ClientGoatBotFullService(client: PreviewGoatCoreClient()))
        let shown = show(VStack {
            TextField("Type", text: .constant(""))
            Color.gray.frame(width: 140, height: 140).background { BotFaceTypingWatch(viewModel: model) }
        })
        return (shown, model.face.cues)
    }

    @MainActor
    private final class Scrolls { var count = 0 }

    private func openQuestion(_ scrolls: Scrolls) async throws -> HostedScreen {
        let model = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: PreviewGoatCoreClient())
        await model.load()
        let request = try XCTUnwrap(ThreadPendingRequests.questions(in: model.messages).first)
        let shown = show(
            ThreadPendingQuestionCard(
                request: request, isCollapsed: .constant(false), isResponding: false, drafts: .constant([:]), onSubmit: { _ in }, onDismiss: {}
            )
            .environment(\.pendingSlotScroller, PendingSlotScroller { _, _ in scrolls.count += 1 })
        )
        await settle(shown)
        return shown
    }

    private func focusAField(in shown: HostedScreen) throws {
        let field = try XCTUnwrap(
            HostedScreen.views(in: shown.window).first { $0 is UITextField || ($0 as? UITextView)?.isEditable == true }, "a text field"
        )
        XCTAssertTrue(field.becomeFirstResponder())
    }

    // MARK: - Hosting

    private static var bounds: CGRect { UIScreen.main.bounds }
    private static let oldFrameAtTheBottom = "an old frame that reaches the bottom of a small screen"
    private static var showsWithoutAKeyboard: [(String, CGRect)] {
        [
            ("an empty frame at the bottom", CGRect(x: 0, y: bounds.height, width: bounds.width, height: 0)),
            ("the frame from before the turn", CGRect(x: 0, y: bounds.width, width: bounds.width, height: 224)),
            // Only the missing focus tells this one from a keyboard.
            (oldFrameAtTheBottom, CGRect(x: 0, y: bounds.height - 328, width: bounds.width, height: 328)),
        ]
    }

    private func requireScene() throws {
        guard UIDevice.current.userInterfaceIdiom == .phone else { throw XCTSkip("An iPad does not turn when the app asks") }
        guard UIApplication.shared.connectedScenes.contains(where: { $0 is UIWindowScene }) else {
            throw XCTSkip("No host app, so there is no scene to turn and no focus to ask for")
        }
    }

    private func show(_ view: some View) -> HostedScreen {
        let shown = HostedScreen(view.environment(\.goatPalette, .light).environment(\.locale, Locale(identifier: "en")))
        screen = shown
        return shown
    }

    /// Some turns of the main queue, in which SwiftUI draws what a notification changed.
    private func settle(_ shown: HostedScreen) async {
        var turns = 0
        await shown.wait { turns += 1; return turns > 20 }
    }

    /// UIKit posts its keyboard notifications during an animation and just after it, if it posts any.
    private func waitForQuiet(_ shown: HostedScreen) async {
        let start = ContinuousClock.now
        await shown.wait(seconds: 15) { max(start, self.lastKeyboardNotification).duration(to: .now) > .seconds(1) }
    }

    /// The first keyboard after a while takes several seconds.
    private func waitForTheKeyboard(after focus: () -> Void) async {
        let shown = expectation(forNotification: UIResponder.keyboardDidShowNotification, object: nil)
        focus()
        await fulfillment(of: [shown], timeout: 30)
    }

    private func turn(to orientation: UIInterfaceOrientationMask) async {
        guard let screen, let scene = screen.window.windowScene else { return XCTFail("No scene to turn") }
        let wantsLandscape = orientation != .portrait
        func hasTurned() -> Bool { scene.effectiveGeometry.interfaceOrientation.isLandscape == wantsLandscape }
        // UIKit refuses to turn while something moves, so ask until it does.
        for _ in 0..<20 where !hasTurned() {
            scene.requestGeometryUpdate(.iOS(interfaceOrientations: orientation))
            await screen.wait(seconds: 0.5) { hasTurned() }
        }
        XCTAssertTrue(hasTurned(), "the scene turned")
        await waitForQuiet(screen)
    }

    private func postShow(_ endFrame: CGRect) {
        for name in [UIResponder.keyboardWillShowNotification, UIResponder.keyboardDidShowNotification] {
            NotificationCenter.default.post(
                name: name, object: UIScreen.main, userInfo: [UIResponder.keyboardFrameEndUserInfoKey: NSValue(cgRect: endFrame)]
            )
        }
    }
}
#endif
