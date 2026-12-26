import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// #6702 fix-check, hosted in UIKit on an iOS simulator:
/// P1-1 (regression): the shown composer slot must not clip the '@' and '/' menus that float above the bar.
/// P1-2: the hidden slot's text view takes no focus, no typing and no hardware Return.
/// P1-3: a tap on the custom answer's pill focuses its field; only taps elsewhere on the card close the keyboard.
/// P14C-08: the card slot's margins and the background work card are not feed taps.
@MainActor
final class S8P11ComposerSlotIOSTests: XCTestCase {
    @Observable
    final class Probe {
        var frames: [String: CGRect] = [:]
    }

    func testTheShownSlotKeepsItsSlashMenuVisible() async throws {
        #if canImport(UIKit)
        let viewModel = ThreadDetailViewModel(
            threadID: "thr-ios-scaffold", machineID: "mac-studio", client: PreviewGoatCoreClient().settlingPendingQuestions()
        )
        await viewModel.load()
        XCTAssertFalse(viewModel.isComposerSlotHidden)
        let probe = Probe()
        let root = VStack(spacing: 0) {
            Color.clear.frame(maxHeight: .infinity)
            ThreadComposerBarView(viewModel: viewModel, onMessageSent: {})
                .threadComposerSlotHidden(false)
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { probe.frames["composer"] = $0 }
        }
        let (window, controller) = host(root)
        defer { window.isHidden = true }
        window.backgroundColor = .red
        controller.view.backgroundColor = .clear
        controller.additionalSafeAreaInsets = UIEdgeInsets(top: 0, left: 0, bottom: 336, right: 0)
        settle(controller)

        viewModel.draftText = "/"
        settle(controller)
        let textView = try XCTUnwrap(Self.first(ComposerKeyTextView.self, in: controller.view))
        textView.selectedRange = NSRange(location: 1, length: 0)
        textView.delegate?.textViewDidChangeSelection?(textView)
        settle(controller, seconds: 0.6)

        let composer = try XCTUnwrap(probe.frames["composer"])
        let menu = try XCTUnwrap(
            Self.all(ThreadFeedTapRegionView.self, in: controller.view)
                .filter { $0.kind == .excluded }
                .map { $0.convert($0.bounds, to: window) }
                .first { $0.height > 40 },
            "the '/' menu laid out"
        )
        XCTAssertLessThanOrEqual(menu.maxY, composer.minY + 1, "the menu floats above the bar: \(menu) over \(composer)")
        // Drawn: with the slot clipped to the bar the whole menu area shows the red window behind it (0 on ecc717de57).
        // Shown, its rows' text covers about a tenth of the area (the menu's material does not render through
        // CALayer.render), so anything over 3% is the menu.
        let drawn = Self.nonBackgroundFraction(in: menu.insetBy(dx: 8, dy: 8), of: window)
        XCTAssertGreaterThan(drawn, 0.03, "the '/' menu above the composer is not drawn (\(drawn) of its area)")
        #else
        throw XCTSkip("iOS only")
        #endif
    }

    @Observable
    final class Draft {
        var text = "ask /"
        var caret: Int?
        @ObservationIgnored var reported: [Int] = []
    }

    /// A menu's pick sets the caret from outside. Wherever the person taps next is reported, also at the last place that was.
    func testACaretSetFromOutsideDoesNotHideTheNextTap() async throws {
        #if canImport(UIKit)
        struct Editor: View {
            @Bindable var draft: Draft

            var body: some View {
                ComposerTextEditor(
                    text: $draft.text, placeholder: "", textColor: .label, placeholderColor: .secondaryLabel, tintColor: .label,
                    enterBehavior: .send, onSelectionChange: { draft.reported.append($0) },
                    cursorRequest: draft.caret, onCursorApplied: { draft.caret = nil }, onSubmit: { _ in }
                )
            }
        }
        let draft = Draft()
        let (window, controller) = host(Editor(draft: draft))
        defer { window.isHidden = true }
        settle(controller)
        let textView = try XCTUnwrap(Self.first(ComposerKeyTextView.self, in: controller.view))
        func tap(at caret: Int) {
            textView.selectedRange = NSRange(location: caret, length: 0)
            textView.delegate?.textViewDidChangeSelection?(textView)
        }
        tap(at: 5)
        XCTAssertEqual(draft.reported.last, 5, "a tap behind the text that was there from the start")
        tap(at: 2)
        XCTAssertEqual(draft.reported.last, 2)
        draft.caret = 4
        settle(controller)
        XCTAssertEqual(textView.selectedRange.location, 4)
        draft.reported = []
        tap(at: 2)
        XCTAssertEqual(draft.reported, [2])
        #else
        throw XCTSkip("iOS only")
        #endif
    }

    func testTheHiddenSlotsEditorTakesNoFocusTypingOrReturn() async throws {
        #if canImport(UIKit)
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: PreviewGoatCoreClient())
        await viewModel.load()
        XCTAssertTrue(viewModel.isComposerSlotHidden)
        let root = VStack(spacing: 0) {
            Color.clear.frame(maxHeight: .infinity)
            ThreadComposerBarView(viewModel: viewModel, onMessageSent: {})
                .threadComposerSlotHidden(viewModel.isComposerSlotHidden)
        }
        let (window, controller) = host(root)
        defer { window.isHidden = true }
        settle(controller)
        let textView = try XCTUnwrap(Self.first(ComposerKeyTextView.self, in: controller.view), "the mounted editor")
        XCTAssertFalse(textView.canBecomeFirstResponder, "hardware Tab cannot move focus into the hidden editor")
        XCTAssertFalse(textView.becomeFirstResponder())
        XCTAssertFalse(textView.isEditable, "no typing")
        XCTAssertEqual(textView.keyCommands?.count ?? 0, 0, "no hardware Return or Command-Return")

        viewModel.composerFocusRequest = ComposerFocusRequest(id: 41, selection: .end)
        settle(controller)
        XCTAssertFalse(textView.isFirstResponder, "a focus request already queued does not focus the hidden editor")
        #else
        throw XCTSkip("iOS only")
        #endif
    }

    func testTheCardSlotMarginAndTheStatusLineAreNotFeedTaps() async throws {
        #if canImport(UIKit)
        let viewModel = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: PreviewGoatCoreClient())
        await viewModel.load()
        let probe = Probe()
        let root = ThreadComposerColumn {
            Color.gray.frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(ThreadFeedTapRecognizer {})
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { probe.frames["feed"] = $0 }
        } pending: {
            ThreadStatusLineView(
                line: ThreadStatusLine(symbol: .task, parts: [.init(text: "Running: pnpm test")], stop: .tasks, isStopping: false),
                onOpen: {}, onStop: {}
            )
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { probe.frames["background"] = $0 }
            ThreadPendingRequestsView(viewModel: viewModel)
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { probe.frames["pending"] = $0 }
        } composer: {
            EmptyView()
        }
        let (window, controller) = host(root)
        defer { window.isHidden = true }
        settle(controller)
        let marker = try XCTUnwrap(Self.first(ThreadFeedTapRecognizer.MarkerView.self, in: controller.view))
        let coordinator = try XCTUnwrap(marker.coordinator)
        let feed = try XCTUnwrap(probe.frames["feed"])
        let background = try XCTUnwrap(probe.frames["background"])
        let pending = try XCTUnwrap(probe.frames["pending"])
        let touched = controller.view!
        XCTAssertTrue(coordinator.acceptsTap(at: CGPoint(x: feed.midX, y: feed.midY), touchedView: touched), "the feed is a feed tap")
        XCTAssertFalse(coordinator.acceptsTap(at: CGPoint(x: background.midX, y: background.midY), touchedView: touched),
                       "the status line is not (P14C-08)")
        XCTAssertFalse(coordinator.acceptsTap(at: CGPoint(x: pending.minX + 6, y: pending.midY), touchedView: touched),
                       "the slot's side margin is not (P14C-08)")
        XCTAssertFalse(coordinator.acceptsTap(at: CGPoint(x: pending.midX, y: pending.maxY - 4), touchedView: touched),
                       "the slot's bottom margin is not")
        #else
        throw XCTSkip("iOS only")
        #endif
    }

    func testATapOnTheCustomAnswerPillFocusesItsFieldAndOnlyOtherCardTapsCloseTheKeyboard() async throws {
        #if canImport(UIKit)
        let viewModel = ThreadDetailViewModel(threadID: "thr-keychain", machineID: "mac-studio", client: PreviewGoatCoreClient())
        await viewModel.load()
        let request = try XCTUnwrap(ThreadPendingRequests.questions(in: viewModel.messages).first)
        let question = try XCTUnwrap(request.questions.first { $0.allowCustomAnswer }, "a question with a custom answer")
        let targets = ThreadQuestionCardTapTargets()
        let probe = Probe()
        let root = ThreadPendingQuestionCard(
            request: request, isCollapsed: .constant(false), isResponding: false, drafts: .constant([:]),
            onSubmit: { _ in }, onDismiss: {}, tapTargets: targets
        )
        .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { probe.frames["card"] = $0 }
        .frame(maxHeight: .infinity, alignment: .top)
        let (window, controller) = host(root)
        defer { window.isHidden = true }
        settle(controller)

        let card = try XCTUnwrap(probe.frames["card"])
        let pill = try XCTUnwrap(targets.answerFields[question.id], "the pill's frame is recorded")
        let field = try XCTUnwrap(Self.firstTextInput(in: controller.view), "the custom answer field")
        let fieldFrame = field.convert(field.bounds, to: window).offsetBy(dx: -card.minX, dy: -card.minY)
        let fieldCenter = CGPoint(x: fieldFrame.midX, y: fieldFrame.midY)
        XCTAssertTrue(pill.contains(fieldCenter), "the recorded pill \(pill) holds the field \(fieldFrame)")
        XCTAssertEqual(targets.resolve(fieldCenter), .focusAnswer(questionID: question.id),
                       "a tap on the field focuses it and never closes the keyboard")
        XCTAssertEqual(targets.resolve(CGPoint(x: pill.minX + 4, y: pill.midY)), .focusAnswer(questionID: question.id),
                       "a tap on the pill's padding focuses the field (RN's whole pill is the TextInput)")
        XCTAssertEqual(targets.resolve(CGPoint(x: pill.midX, y: pill.minY - 4)), .closeKeyboard,
                       "card space beside the pill still closes the keyboard")
        #else
        throw XCTSkip("iOS only")
        #endif
    }

    #if canImport(UIKit)
    private func host<V: View>(_ root: V) -> (UIWindow, UIHostingController<V>) {
        let controller = UIHostingController(rootView: root)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 393, height: 852))
        window.rootViewController = controller
        window.isHidden = false
        return (window, controller)
    }

    private func settle(_ controller: UIViewController, seconds: TimeInterval = 0.3) {
        let end = Date().addingTimeInterval(seconds)
        repeat {
            controller.view.setNeedsLayout()
            controller.view.layoutIfNeeded()
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        } while Date() < end
    }

    private static func all<T: UIView>(_ type: T.Type, in view: UIView) -> [T] {
        ((view as? T).map { [$0] } ?? []) + view.subviews.flatMap { all(type, in: $0) }
    }

    private static func first<T: UIView>(_ type: T.Type, in view: UIView) -> T? {
        all(type, in: view).first
    }

    private static func firstTextInput(in view: UIView) -> UIView? {
        if view is UITextField { return view }
        if let textView = view as? UITextView, textView.isEditable { return view }
        for subview in view.subviews {
            if let found = firstTextInput(in: subview) { return found }
        }
        return nil
    }

    /// The share of pixels in `rect` that are not the window's red background.
    private static func nonBackgroundFraction(in rect: CGRect, of window: UIWindow) -> Double {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let image = UIGraphicsImageRenderer(bounds: window.bounds, format: format).image { context in
            window.layer.render(in: context.cgContext)
        }
        guard let cgImage = image.cgImage, let data = cgImage.dataProvider?.data, let bytes = CFDataGetBytePtr(data) else { return 0 }
        let perPixel = cgImage.bitsPerPixel / 8
        var total = 0
        var other = 0
        for y in Int(rect.minY)..<Int(rect.maxY) where y >= 0 && y < cgImage.height {
            for x in Int(rect.minX)..<Int(rect.maxX) where x >= 0 && x < cgImage.width {
                let offset = y * cgImage.bytesPerRow + x * perPixel
                let first = Int(bytes[offset]), second = Int(bytes[offset + 1]), third = Int(bytes[offset + 2])
                // BGRA or RGBA: pure red is one channel at 255 and the other two near 0.
                let isRed = (first > 240 && second < 20 && third < 20) || (third > 240 && first < 20 && second < 20)
                total += 1
                if !isRed { other += 1 }
            }
        }
        return total == 0 ? 0 : Double(other) / Double(total)
    }
    #endif
}

