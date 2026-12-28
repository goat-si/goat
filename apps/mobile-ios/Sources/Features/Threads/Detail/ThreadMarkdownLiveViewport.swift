#if canImport(UIKit)
import UIKit

/// Which part of a growing reply is drawn. UIKit draws every paragraph in the viewport of a text view again on each layout,
/// and the viewport of a text view that does not scroll is the whole text. So each piece of a long reply cost more than the
/// one before it. While pieces arrive, the viewport is what the scroll view around it shows and half a screen on both sides.
///
/// Nothing may stay blank: a scroll that leaves the drawn part draws the next one before the frame is shown, and the whole
/// text is drawn as soon as no piece came for a second or the reply is finished.
@MainActor
final class ThreadMarkdownLiveViewport {
    static let margin: CGFloat = 0.5
    static let pause: Duration = .seconds(1)

    private unowned let view: UITextView
    private weak var scroll: UIScrollView?
    private var observations: [NSKeyValueObservation] = []
    private var rest: Task<Void, Never>?
    private var checksAgain = false
    private var isNarrow = false
    /// What the last layout drew. Nil when it was everything.
    private var drawn: CGRect?

    init(_ view: UITextView) { self.view = view }

    deinit { rest?.cancel() }

    /// A piece arrived.
    func textChanged() {
        guard #available(iOS 27.0, *) else { return }
        isNarrow = true
        rest?.cancel()
        rest = Task { [weak self] in
            try? await Task.sleep(for: Self.pause)
            if !Task.isCancelled { self?.drawEverything() }
        }
    }

    /// The reply paused.
    func drawEverything() {
        let wasPart = drawn != nil
        forget()
        if wasPart { layOut() }
    }

    /// The reply is finished. The view does not ask for the bounds any more, so nothing here may act on a scroll either.
    func finish() {
        drawEverything()
        detach()
    }

    /// The text is about to go, so nothing is drawn for it.
    func forget() {
        rest?.cancel()
        rest = nil
        isNarrow = false
        drawn = nil
    }

    /// The view left its place.
    func detach() {
        observations = []
        scroll = nil
    }

    func bounds(within all: CGRect) -> CGRect {
        drawn = nil
        guard isNarrow, let shown = shown(), all.height > shown.height * (1 + 2 * Self.margin) else { return all }
        let top = min(max(shown.minY - shown.height * Self.margin, all.minY), all.maxY - 1)
        let bottom = max(min(shown.maxY + shown.height * Self.margin, all.maxY), top + 1)
        let part = CGRect(x: all.minX, y: top, width: all.width, height: bottom - top)
        drawn = part
        return part
    }

    /// Draws the part on the screen if the last layout did not.
    func keepUp() {
        guard let drawn, let shown = shown() else { return }
        let top = max(shown.minY, view.bounds.minY), bottom = min(shown.maxY, view.bounds.maxY)
        if top < bottom, top < drawn.minY - 0.5 || bottom > drawn.maxY + 0.5 { layOut() }
    }

    /// The part of the text view that the scroll view around it shows, which can lie outside of the text.
    private func shown() -> CGRect? {
        guard view.window != nil else { return nil }
        if scroll == nil { attach() }
        guard let scroll, scroll.bounds.height > 0 else { return nil }
        return scroll.convert(scroll.bounds, to: view)
    }

    private func attach() {
        guard let scroll = sequence(first: view.superview, next: { $0?.superview }).lazy.compactMap({ $0 as? UIScrollView }).first else { return }
        self.scroll = scroll
        observations = [
            scroll.observe(\.contentOffset) { [weak self] _, _ in MainActor.assumeIsolated { self?.keepUp() } },
            // The window got higher at the same offset.
            scroll.observe(\.bounds) { [weak self] _, _ in MainActor.assumeIsolated { self?.keepUp() } },
            // Another row got a new height. The rows get their places after this.
            scroll.observe(\.contentSize) { [weak self] _, _ in MainActor.assumeIsolated { self?.keepUpLater() } },
        ]
    }

    private func keepUpLater() {
        guard drawn != nil, !checksAgain else { return }
        checksAgain = true
        DispatchQueue.main.async { [weak self] in
            self?.checksAgain = false
            self?.keepUp()
        }
    }

    private func layOut() {
        view.textLayoutManager?.textViewportLayoutController.layoutViewport()
    }
}
#endif
