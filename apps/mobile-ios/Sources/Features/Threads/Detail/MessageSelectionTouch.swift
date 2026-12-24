#if canImport(UIKit)
import UIKit
import UIKit.UIGestureRecognizerSubclass

/// Watches the finger that selects words in a message, and never takes a touch from anybody.
///
/// UIKit leaves two things to a text view that scrolls by itself, and a message does not. While a handle is held at the edge of the
/// feed, the feed goes on. And a press that closes the keyboard moves the feed under the finger. UIKit then asks for the words at the
/// finger again, and gets those that were pressed.
final class MessageSelectionTouch: UIGestureRecognizer {
    struct Press: Equatable {
        /// Where the finger came down and where the text stood then, in the window.
        let finger: CGPoint
        let text: CGPoint

        /// The finger went somewhere. One that holds a word trembles.
        func hasLeft(_ now: CGPoint) -> Bool { hypot(now.x - finger.x, now.y - finger.y) >= 10 }

        /// The place in the text that was pressed, when the text moved away from a finger that stood still.
        func placeLeftBehind(finger now: CGPoint, text moved: CGPoint) -> CGPoint? {
            guard !hasLeft(now), abs(moved.y - text.y) > 4 else { return nil }
            return CGPoint(x: finger.x - text.x, y: finger.y - text.y)
        }
    }

    /// How close to the edge of the feed a finger makes it scroll.
    static let edge: CGFloat = 44
    static let step: CGFloat = 72
    static let stepSeconds: CFTimeInterval = 0.3

    /// The way to scroll for a finger at `y`: up, not at all or down. Only while there is more of the text that way.
    static func direction(finger y: CGFloat, visible: ClosedRange<CGFloat>, text: ClosedRange<CGFloat>) -> CGFloat {
        guard visible.upperBound - visible.lowerBound > edge * 3 else { return 0 }
        if y < visible.lowerBound + edge { return text.lowerBound < visible.lowerBound ? -1 : 0 }
        if y > visible.upperBound - edge { return text.upperBound > visible.upperBound ? 1 : 0 }
        return 0
    }

    /// Whether a finger at `point` takes one of the two handles, of which the first stands on its line and the second hangs below.
    static func takesHandle(at point: CGPoint, start: CGRect, end: CGRect) -> Bool {
        let reach: CGFloat = 28
        return hypot(point.x - start.midX, point.y - start.minY) < reach || hypot(point.x - end.midX, point.y - end.maxY) < reach
    }

    private var finger: UITouch?
    private var press: Press?
    /// The press and the place of the finger after it left, for as long as UIKit ends its own gesture.
    private var lastPress: (press: Press, finger: CGPoint)?
    private var forgetsLastPress: DispatchWorkItem?
    /// The finger took a handle. UIKit tells the new selection only when the finger leaves.
    private var hasHandle = false
    private var before = NSRange(location: 0, length: 0)
    private var link: CADisplayLink?
    private var nextStep: CFTimeInterval = 0

    init() {
        super.init(target: nil, action: nil)
        cancelsTouchesInView = false
        delaysTouchesBegan = false
        delaysTouchesEnded = false
    }

    private var text: UITextView? { view as? UITextView }

    private var feed: UIScrollView? {
        sequence(first: view?.superview, next: { $0?.superview }).lazy.compactMap { $0 as? UIScrollView }.first
    }

    /// The finger drags a selection. In a scroll the selection stays what it was, and a finger that holds one word drags nothing.
    private var isSelecting: Bool {
        guard let text, text.isFirstResponder, let finger, let press else { return false }
        return hasHandle || (text.selectedRange.length > 0 && text.selectedRange != before && press.hasLeft(finger.location(in: nil)))
    }

    override func canPrevent(_ other: UIGestureRecognizer) -> Bool { false }
    override func canBePrevented(by other: UIGestureRecognizer) -> Bool { false }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        guard finger == nil, let touch = touches.first, let text else { return }
        finger = touch
        forgetsLastPress?.cancel()
        lastPress = nil
        before = text.isFirstResponder ? text.selectedRange : NSRange(location: 0, length: 0)
        let point = touch.location(in: text)
        hasHandle = before.length > 0 && text.selectedTextRange.map {
            Self.takesHandle(at: point, start: text.caretRect(for: $0.start), end: text.caretRect(for: $0.end))
        } == true
        press = Press(finger: touch.location(in: nil), text: text.convert(CGPoint.zero, to: nil))
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) {
        guard link == nil, isSelecting, direction != 0 else { return }
        // Not at once: a handle near the edge can also be moved by one letter.
        nextStep = CACurrentMediaTime() + Self.stepSeconds
        let link = CADisplayLink(target: self, selector: #selector(tick))
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) {
        guard let finger, touches.contains(finger) else { return }
        if let press, before.length == 0 {
            lastPress = (press, finger.location(in: nil))
            let forget = DispatchWorkItem { [weak self] in self?.lastPress = nil }
            forgetsLastPress = forget
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.2, execute: forget)
        }
        end()
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) {
        if let finger, touches.contains(finger) { end() }
    }

    override func reset() {
        super.reset()
        stop()
        finger = nil
        press = nil
    }

    private func end() {
        stop()
        finger = nil
        press = nil
        state = .failed
    }

    private func stop() {
        link?.invalidate()
        link = nil
        nextStep = 0
    }

    /// Where to look for the words UIKit wants at `point`: at the pressed place when `point` is where the finger still is.
    func place(for point: CGPoint) -> CGPoint {
        guard before.length == 0, let view, let press = press ?? lastPress?.press, let now = finger?.location(in: nil) ?? lastPress?.finger else { return point }
        let text = view.convert(CGPoint.zero, to: nil)
        guard let place = press.placeLeftBehind(finger: now, text: text), hypot(point.x + text.x - now.x, point.y + text.y - now.y) < 24
        else { return point }
        return place
    }

    // MARK: At the edge of the feed

    private var direction: CGFloat {
        // A finger that scrolls the feed itself has it.
        guard let finger, let view, let feed, feed.window != nil, !feed.isDragging else { return 0 }
        let visible = feed.convert(feed.bounds.inset(by: feed.adjustedContentInset), to: nil)
        let text = view.convert(view.bounds, to: nil)
        guard visible.maxY > visible.minY, text.maxY > text.minY else { return 0 }
        return Self.direction(finger: finger.location(in: nil).y, visible: visible.minY...visible.maxY, text: text.minY...text.maxY)
    }

    @objc private func tick(_ link: CADisplayLink) {
        let direction = direction
        guard direction != 0, isSelecting, let feed else { return stop() }
        guard link.timestamp >= nextStep else { return }
        nextStep = link.timestamp + Self.stepSeconds
        let insets = feed.adjustedContentInset
        let last = max(-insets.top, feed.contentSize.height + insets.bottom - feed.bounds.height)
        let next = min(last, max(-insets.top, feed.contentOffset.y + direction * Self.step))
        guard abs(next - feed.contentOffset.y) > 0.5 else { return }
        // An animated scroll, which both feeds take for the reader's own. UIKit finds the words at the finger by itself.
        feed.setContentOffset(CGPoint(x: feed.contentOffset.x, y: next), animated: true)
    }
}

extension GoatSelectableProseUITextView {
    private var selectionTouch: MessageSelectionTouch? {
        gestureRecognizers?.lazy.compactMap { $0 as? MessageSelectionTouch }.first
    }

    override func closestPosition(to point: CGPoint) -> UITextPosition? {
        super.closestPosition(to: selectionTouch?.place(for: point) ?? point)
    }

    override func closestPosition(to point: CGPoint, within range: UITextRange) -> UITextPosition? {
        super.closestPosition(to: selectionTouch?.place(for: point) ?? point, within: range)
    }

    override func characterRange(at point: CGPoint) -> UITextRange? {
        super.characterRange(at: selectionTouch?.place(for: point) ?? point)
    }
}
#endif
