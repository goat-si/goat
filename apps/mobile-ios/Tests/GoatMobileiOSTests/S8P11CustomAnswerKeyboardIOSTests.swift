import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// #6702 (coordinator, before the relay run): with the keyboard up and both cards pending, focusing "Or type a custom
/// answer" must bring the field above the keyboard. RN's card scrolls its questions in a ScrollView with Submit pinned
/// under it (PendingUserInputCard.tsx:198-235) and UIKit scrolls the focused input into view; here the card's own scroll
/// and the card slot scroll to the field and to Submit when the field takes focus. Hosted in UIKit with the keyboard as
/// a bottom safe-area inset, with room for the approval feedback composer.
@MainActor
final class S8P11CustomAnswerKeyboardIOSTests: XCTestCase {
    func testFocusingTheCustomAnswerBringsItAboveTheKeyboard() async throws {
        #if canImport(UIKit)
        let viewModel = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: PreviewGoatCoreClient())
        await viewModel.load()
        XCTAssertFalse(ThreadPendingRequests.questions(in: viewModel.messages).isEmpty, "the Keychain thread has a question")
        XCTAssertFalse(ThreadPendingRequests.approvals(in: viewModel.messages).isEmpty, "and an approval")
        let root = ThreadComposerColumn(
            pendingTopReserve: 0,
            pendingMaxHeight: ThreadPendingRequestsLayout.effectiveMaxHeight(
                hasSimultaneousCards: ThreadPendingRequestsLayout.hasSimultaneousCards(messages: viewModel.messages)
            )
        ) {
            Color.gray.frame(maxWidth: .infinity, maxHeight: .infinity)
        } pending: {
            ThreadPendingRequestsView(viewModel: viewModel)
        } composer: {
            Color.clear.frame(height: 66)
        }
        let controller = UIHostingController(rootView: root)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 393, height: 852))
        window.rootViewController = controller
        window.isHidden = false
        defer { window.isHidden = true }
        let keyboardTop: CGFloat = 852 - 336
        controller.additionalSafeAreaInsets = UIEdgeInsets(top: 100, left: 0, bottom: 336, right: 0)
        settle(controller)

        let field = try XCTUnwrap(Self.firstTextInput(in: controller.view), "the custom answer field")
        let before = field.convert(field.bounds, to: window)
        XCTAssertGreaterThan(before.minY, keyboardTop, "the field starts below the keyboard, as on the device")
        XCTAssertTrue(field.becomeFirstResponder(), "the field takes focus")
        settle(controller, seconds: 1.2)
        let after = field.convert(field.bounds, to: window)
        XCTAssertLessThanOrEqual(after.maxY, keyboardTop - 66 + 0.5, "focused field \(after) is under the keyboard at \(keyboardTop)")
        XCTAssertGreaterThanOrEqual(after.minY, 100 - 0.5, "and not under the header")
        #else
        throw XCTSkip("iOS only: UIKit keyboard safe area and focus")
        #endif
    }

    #if canImport(UIKit)
    private func settle(_ controller: UIViewController, seconds: TimeInterval = 0.3) {
        let end = Date().addingTimeInterval(seconds)
        repeat {
            controller.view.setNeedsLayout()
            controller.view.layoutIfNeeded()
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        } while Date() < end
    }

    private static func firstTextInput(in view: UIView) -> UIView? {
        if view is UITextField { return view }
        if let textView = view as? UITextView, textView.isEditable { return view }
        for subview in view.subviews {
            if let found = firstTextInput(in: subview) { return found }
        }
        return nil
    }
    #endif
}
