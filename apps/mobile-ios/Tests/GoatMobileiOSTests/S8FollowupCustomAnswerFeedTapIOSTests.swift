import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Follow-up to #6702, keeper device run on 199585f931, item 1: with the custom answer focused and the keyboard up, a
/// feed tap keeps the keyboard (RN collapseComposer blurs only the composer), but the cards slid back and the focused
/// field ended behind the keyboard (near y 788, keyboard top 516). The feed tap must bring the focused field and Submit
/// back above the keyboard. Hosted in UIKit with the keyboard as a bottom safe-area inset; the slide is made by putting
/// the card slot back at its top, the feed tap is the view model's composer blur that the feed recognizer sends.
@MainActor
final class S8FollowupCustomAnswerFeedTapIOSTests: XCTestCase {
    func testAFeedTapBringsTheFocusedCustomAnswerBackAboveTheKeyboard() async throws {
        #if canImport(UIKit)
        let viewModel = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: PreviewGoatCoreClient())
        await viewModel.load()
        let root = ThreadComposerColumn {
            Color.gray.frame(maxWidth: .infinity, maxHeight: .infinity)
        } pending: {
            ThreadPendingRequestsView(viewModel: viewModel)
        } composer: {
            EmptyView()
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
        XCTAssertTrue(field.becomeFirstResponder())
        settle(controller, seconds: 1.2)
        XCTAssertLessThanOrEqual(field.convert(field.bounds, to: window).maxY, keyboardTop + 0.5, "focused field is in view first")

        // The cards slide back: the card slot returns to its top.
        let slot = try XCTUnwrap(Self.scrollViews(around: field).last, "the card slot's scroll view")
        slot.setContentOffset(CGPoint(x: 0, y: -slot.adjustedContentInset.top), animated: false)
        settle(controller)
        XCTAssertGreaterThan(field.convert(field.bounds, to: window).maxY, keyboardTop, "the slide put the field under the keyboard")

        viewModel.requestComposerBlur()
        settle(controller, seconds: 1.2)
        XCTAssertTrue(field.isFirstResponder, "a feed tap leaves the card's keyboard up")
        let after = field.convert(field.bounds, to: window)
        XCTAssertLessThanOrEqual(after.maxY, keyboardTop + 0.5, "after a feed tap the focused field \(after) is under the keyboard at \(keyboardTop)")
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

    /// The scroll views holding `view`, innermost first.
    private static func scrollViews(around view: UIView) -> [UIScrollView] {
        var result: [UIScrollView] = []
        var current = view.superview
        while let candidate = current {
            if let scroll = candidate as? UIScrollView, !(candidate is UITextView) { result.append(scroll) }
            current = candidate.superview
        }
        return result
    }
    #endif
}

