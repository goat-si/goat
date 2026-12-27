import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Pass 11 P11T-05 on iOS (keeper device run of d2becc1c1a7, iPhone 17e, keyboard up, approval card showing): a
/// four-row '/' menu pushed the composer from y 460-504 to 484-528, under the keyboard at about 516. The menu sat in
/// the composer's own stack, so it made the composer taller. Hosted in UIKit with the real composer bar and its
/// UITextView: the caret goes after '/', the slash menu opens, and the composer must keep its height.
@MainActor
final class S8P11ColumnKeyboardIOSTests: XCTestCase {
    @Observable
    final class Probe {
        var composerFrame: CGRect = .zero
    }

    func testOpeningTheSlashMenuDoesNotMakeTheComposerTaller() async throws {
        #if canImport(UIKit)
        let viewModel = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: PreviewGoatCoreClient())
        await viewModel.load()
        let probe = Probe()
        let root = VStack(spacing: 0) {
            Color.clear.frame(maxHeight: .infinity)
            ThreadComposerBarView(viewModel: viewModel, onMessageSent: {})
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { probe.composerFrame = $0 }
        }
        let controller = UIHostingController(rootView: root)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 393, height: 852))
        window.rootViewController = controller
        window.isHidden = false
        defer { window.isHidden = true }
        // The software keyboard: 336 pt from the bottom, as on an iPhone 17e.
        controller.additionalSafeAreaInsets = UIEdgeInsets(top: 0, left: 0, bottom: 336, right: 0)
        // This thread waits for an answer, so the first letter brings a line that says so. The menu is measured against that.
        viewModel.draftText = "a"
        settle(controller)
        let closed = probe.composerFrame
        XCTAssertGreaterThan(closed.height, 0, "the composer laid out")
        XCTAssertNil(Self.menuHeight(in: controller.view), "no menu yet")

        viewModel.draftText = "/"
        settle(controller)
        let textView = try XCTUnwrap(Self.firstTextView(in: controller.view), "the composer's UITextView")
        textView.selectedRange = NSRange(location: 1, length: 0)
        textView.delegate?.textViewDidChangeSelection?(textView)
        settle(controller)
        XCTAssertNotNil(viewModel.slashTrigger(cursorUTF16: 1), "the caret after '/' opens the slash menu")
        XCTAssertNotNil(Self.menuHeight(in: controller.view), "the menu is on the screen")
        XCTAssertGreaterThanOrEqual(
            ComposerSlashCommandCatalog.matches(viewModel.slashContext(
                canOpenStatus: false, canOpenBoard: false, offersFork: false, canClear: false, cursorUTF16: 1
            ), query: "").count, 3,
            "the menu has its rows (/model, /status, /side; the device also had /board)"
        )
        XCTAssertEqual(probe.composerFrame.height, closed.height, accuracy: 0.5,
                       "the open '/' menu made the composer taller: \(closed) -> \(probe.composerFrame)")
        XCTAssertLessThanOrEqual(probe.composerFrame.maxY, 852 - 336 + 0.5, "the composer stays above the keyboard")
        #else
        throw XCTSkip("iOS only: needs the composer's UITextView and UIKit's keyboard safe area")
        #endif
    }

    #if canImport(UIKit)
    private func settle(_ controller: UIViewController) {
        for _ in 0..<6 {
            controller.view.setNeedsLayout()
            controller.view.layoutIfNeeded()
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        }
    }

    /// The floating menus mark their place for the feed's taps. The mark has no height while none is open.
    private static func menuHeight(in view: UIView) -> CGFloat? {
        if let mark = view as? ThreadFeedTapRegionView, mark.kind == .excluded, mark.bounds.height > 40 { return mark.bounds.height }
        return view.subviews.lazy.compactMap { menuHeight(in: $0) }.first
    }

    private static func firstTextView(in view: UIView) -> UITextView? {
        if let textView = view as? UITextView { return textView }
        for subview in view.subviews {
            if let found = firstTextView(in: subview) { return found }
        }
        return nil
    }
    #endif
}
