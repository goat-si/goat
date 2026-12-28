import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Remembers and restores the Threads list's exact scroll offset, as RN restores `searchEntryOffset`
/// (`ThreadsTabHeader.tsx:62-66`, `HomeRouteScreen.tsx:120-132`). Uses iOS 18 `onScrollGeometryChange`
/// for zero-bridge offset reads plus a SINGLE list-level scroll view attachment (eliminating per-row
/// `UIViewRepresentable` bridges on 1,000+ thread lists).
@MainActor
public final class ThreadsScrollOffsetHandle {
    #if canImport(UIKit)
    weak var scrollView: UIScrollView?
    #endif
    var geometryOffset: CGFloat?

    public init() {}

    /// The visual offset from the top of the content, independent of the navigation bar inset.
    public var offset: CGFloat? {
        #if canImport(UIKit)
        if let scrollView {
            return scrollView.contentOffset.y + scrollView.adjustedContentInset.top
        }
        #endif
        return geometryOffset
    }

    public func restore(_ offset: CGFloat) {
        #if canImport(UIKit)
        guard let scrollView else {
            geometryOffset = offset
            return
        }
        let top = scrollView.adjustedContentInset.top
        let maxY = max(-top, scrollView.contentSize.height + scrollView.adjustedContentInset.bottom - scrollView.bounds.height)
        scrollView.setContentOffset(CGPoint(x: scrollView.contentOffset.x, y: min(offset - top, maxY)), animated: false)
        geometryOffset = scrollView.contentOffset.y + top
        #else
        geometryOffset = offset
        #endif
    }
}

#if canImport(UIKit)
/// Mounted ONCE at the `List` level (never per row), locates the underlying `UIScrollView`
/// (walking ancestors for legacy row attachment and searching sibling/descendant subviews for
/// list-level attachment) so `restore(_:)` can set exact pixel content offsets.
struct ThreadsScrollViewFinder: UIViewRepresentable {
    let handle: ThreadsScrollOffsetHandle

    func makeUIView(context: Context) -> FinderView {
        let view = FinderView()
        view.handle = handle
        return view
    }

    func updateUIView(_ uiView: FinderView, context: Context) {
        uiView.handle = handle
        guard handle.scrollView == nil else { return }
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
            // 1. Ancestor search (row-level placement, e.g. `ThreadsScrollRestoreTests`).
            var candidate = superview
            while let view = candidate {
                if let scroll = view as? UIScrollView {
                    handle.scrollView = scroll
                    return
                }
                candidate = view.superview
            }
            // 2. Sibling/descendant search (single list-level placement on `List`).
            if let root = superview?.superview ?? superview,
               let scroll = Self.firstScrollView(in: root) {
                handle.scrollView = scroll
            }
        }

        private static func firstScrollView(in view: UIView) -> UIScrollView? {
            if let listScroll = firstListBackingScrollView(in: view) {
                return listScroll
            }
            return firstVerticalScrollView(in: view)
        }

        private static func firstListBackingScrollView(in view: UIView) -> UIScrollView? {
            if let collection = view as? UICollectionView { return collection }
            if let table = view as? UITableView { return table }
            for sub in view.subviews {
                if let found = firstListBackingScrollView(in: sub) { return found }
            }
            return nil
        }

        private static func firstVerticalScrollView(in view: UIView) -> UIScrollView? {
            if let scroll = view as? UIScrollView, !(scroll.alwaysBounceHorizontal && !scroll.alwaysBounceVertical) {
                return scroll
            }
            for sub in view.subviews {
                if let found = firstVerticalScrollView(in: sub) { return found }
            }
            return nil
        }
    }
}
#endif

extension View {
    /// Connects a `ThreadsScrollOffsetHandle` once at the list level using iOS 18 `onScrollGeometryChange`
    /// plus a single scroll view finder for exact pixel `restore(_:)`.
    @ViewBuilder
    func threadsScrollOffset(_ handle: ThreadsScrollOffsetHandle) -> some View {
        #if canImport(UIKit)
        onScrollGeometryChange(for: CGFloat.self) { @Sendable geometry in
            geometry.contentOffset.y + geometry.contentInsets.top
        } action: { _, newOffset in
            handle.geometryOffset = newOffset
        }
        .background(ThreadsScrollViewFinder(handle: handle).frame(width: 0, height: 0))
        #else
        onScrollGeometryChange(for: CGFloat.self) { @Sendable geometry in
            geometry.contentOffset.y + geometry.contentInsets.top
        } action: { _, newOffset in
            handle.geometryOffset = newOffset
        }
        #endif
    }
}
