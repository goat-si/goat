import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Remembers and restores the Threads list's exact scroll offset, as RN restores `searchEntryOffset`
/// (`ThreadsTabHeader.tsx:62-66`, `HomeRouteScreen.tsx:120-132`). SwiftUI's `List` ignores `ScrollPosition`, so the
/// list's own UIKit scroll view is used.
@MainActor
public final class ThreadsScrollOffsetHandle {
    #if canImport(UIKit)
    weak var scrollView: UIScrollView?
    #endif

    public init() {}

    /// The visual offset from the top of the content, independent of the navigation bar inset.
    public var offset: CGFloat? {
        #if canImport(UIKit)
        guard let scrollView else { return nil }
        return scrollView.contentOffset.y + scrollView.adjustedContentInset.top
        #else
        return nil
        #endif
    }

    public func restore(_ offset: CGFloat) {
        #if canImport(UIKit)
        guard let scrollView else { return }
        let top = scrollView.adjustedContentInset.top
        let maxY = max(-top, scrollView.contentSize.height + scrollView.adjustedContentInset.bottom - scrollView.bounds.height)
        scrollView.setContentOffset(CGPoint(x: scrollView.contentOffset.x, y: min(offset - top, maxY)), animated: false)
        #endif
    }
}

#if canImport(UIKit)
/// Placed behind a list row (inside the list's scroll view), finds that scroll view and hands it to the handle.
struct ThreadsScrollViewFinder: UIViewRepresentable {
    let handle: ThreadsScrollOffsetHandle

    func makeUIView(context: Context) -> FinderView {
        let view = FinderView()
        view.handle = handle
        return view
    }

    func updateUIView(_ uiView: FinderView, context: Context) {
        uiView.handle = handle
        uiView.attach()
    }

    final class FinderView: UIView {
        weak var handle: ThreadsScrollOffsetHandle?

        override func didMoveToWindow() {
            super.didMoveToWindow()
            attach()
        }

        func attach() {
            guard let handle, handle.scrollView == nil else { return }
            var candidate = superview
            while let view = candidate {
                if let scroll = view as? UIScrollView {
                    handle.scrollView = scroll
                    return
                }
                candidate = view.superview
            }
        }
    }
}
#endif

extension View {
    /// Connects a `ThreadsScrollOffsetHandle` to the scroll view of the list this row is in.
    @ViewBuilder
    func threadsScrollOffset(_ handle: ThreadsScrollOffsetHandle) -> some View {
        #if canImport(UIKit)
        background(ThreadsScrollViewFinder(handle: handle).frame(width: 0, height: 0))
        #else
        self
        #endif
    }
}
