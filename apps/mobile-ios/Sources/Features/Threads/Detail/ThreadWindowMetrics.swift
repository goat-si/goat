import SwiftUI
#if os(iOS)
import UIKit
#endif

/// The window the thread screen sits in, which RN's layout rules read (`layout.ts:122-157`,
/// `adaptive-viewport.ts:550-581`): its size, its safe-area insets and whether its height is compact.
public struct ThreadWindowMetrics: Sendable, Equatable {
    public var width: CGFloat
    public var height: CGFloat
    public var safeLeft: CGFloat
    public var safeRight: CGFloat
    public var safeTop: CGFloat
    public var safeBottom: CGFloat

    public init(
        width: CGFloat, height: CGFloat,
        safeLeft: CGFloat = 0, safeRight: CGFloat = 0, safeTop: CGFloat = 0, safeBottom: CGFloat = 0
    ) {
        self.width = width
        self.height = height
        self.safeLeft = safeLeft
        self.safeRight = safeRight
        self.safeTop = safeTop
        self.safeBottom = safeBottom
    }

    /// RN `usableWidth`: the window less its horizontal safe areas.
    public var usableWidth: CGFloat { max(0, width - safeLeft - safeRight) }
    public var safeHeight: CGFloat { max(0, height - safeTop - safeBottom) }

    /// The width to plan a bar with before the screen's own reading arrives: the window the person is using.
    @MainActor static var launchUsableWidth: CGFloat {
        #if os(iOS)
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let scene = scenes.first { $0.activationState == .foregroundActive } ?? scenes.first
        if let window = scene?.keyWindow ?? scene?.windows.first, window.bounds.width > 0 {
            return max(0, window.bounds.width - window.safeAreaInsets.left - window.safeAreaInsets.right)
        }
        #endif
        return ThreadHeaderCompactBudget.assumedUsableWidth
    }
}

/// Decides whether `ThreadDetailView` hides the system Back button: only at the iPad split-view detail root
/// (`usesColumns && !hasModalPresentation && pathCount <= 1`, where the fullscreen/sidebar toggle leads).
/// Nested threads/side-chats, iPhone Plus/Pro Max landscape (`usesColumns == false`), and presented modal stacks
/// always keep Back.
public enum ThreadDetailBackPolicy {
    public static func hidesBackButton(
        usesColumns: Bool,
        hasModalPresentation: Bool = false,
        pathCount: Int
    ) -> Bool {
        usesColumns && !hasModalPresentation && pathCount <= 1
    }

    @MainActor
    static func hidesBackButton(
        navigator: GoatNavigator?,
        isSideChatScreen: Bool,
        usesSplitView: Bool
    ) -> Bool {
        if isSideChatScreen && !usesSplitView { return true }
        return hidesBackButton(
            usesColumns: navigator?.usesColumns ?? false,
            hasModalPresentation: !(navigator?.presentations.isEmpty ?? true),
            pathCount: navigator?.path.count ?? 0
        )
    }
}

public extension ThreadHeaderLayout {
    /// RN: split view needs a regular horizontal size class and room for the 280pt sidebar plus the 320pt detail
    /// (`layout.ts:148-151`); only an iPad keeps the Terminal menu (`ThreadGitControls.logic.ts:29-31`).
    static func derive(isPad: Bool, horizontalRegular: Bool, window: ThreadWindowMetrics?) -> ThreadHeaderLayout {
        let wideEnough = (window?.usableWidth ?? 0) >= 280 + 320
        return ThreadHeaderLayout(usesSplitView: horizontalRegular && wideEnough, oneTapTerminal: !isPad)
    }

    /// Uses measured `window` metrics when available, falling back on frame 0 to `usesColumns` so split view never flashes compact chrome.
    static func deriveWithFallback(
        isPad: Bool,
        horizontalRegular: Bool,
        window: ThreadWindowMetrics?,
        usesColumns: Bool
    ) -> ThreadHeaderLayout {
        if let window { return derive(isPad: isPad, horizontalRegular: horizontalRegular, window: window) }
        return ThreadHeaderLayout(usesSplitView: usesColumns && horizontalRegular, oneTapTerminal: !isPad)
    }
}

extension View {
    func threadAdaptiveChatColumn(usesSplitView: Bool) -> some View {
        frame(maxWidth: usesSplitView ? AdaptiveSplitMetrics.chatContentMaxWidth : .infinity, maxHeight: .infinity)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// RN's Board sheet frame (`adaptive-viewport.ts:550-581`) without folds: a phone sheet is full width at 62% of the
/// safe height; a window at least 600 wide gets a card no wider than 880 with 16pt margins at 85%; a short window
/// uses the whole safe height.
public struct ThreadBoardSheetFrame: Sendable, Equatable {
    /// Nil keeps the system's full-width sheet.
    public let cardWidth: CGFloat?
    public let heightFraction: CGFloat

    public static func derive(window: ThreadWindowMetrics, verticalCompact: Bool) -> ThreadBoardSheetFrame {
        let wide = window.usableWidth >= 600
        let width: CGFloat? = wide ? min(880, window.usableWidth - 2 * 16) : nil
        let fraction: CGFloat = verticalCompact ? 1 : (wide ? 0.85 : 0.62)
        return ThreadBoardSheetFrame(cardWidth: width, heightFraction: fraction)
    }
}

#if os(iOS)
/// Reports the hosting window's metrics whenever its layout changes (rotation, Split View, Stage Manager).
struct ThreadWindowMetricsReader: UIViewRepresentable {
    @Binding var metrics: ThreadWindowMetrics?

    func makeUIView(context: Context) -> ReaderView {
        let view = ReaderView()
        view.isUserInteractionEnabled = false
        view.onChange = { next in
            if metrics != next { metrics = next }
        }
        return view
    }

    func updateUIView(_ uiView: ReaderView, context: Context) {
        uiView.onChange = { next in
            if metrics != next { metrics = next }
        }
    }

    final class ReaderView: UIView {
        var onChange: ((ThreadWindowMetrics) -> Void)?

        override func layoutSubviews() {
            super.layoutSubviews()
            report()
        }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            report()
        }

        private func report() {
            guard let window else { return }
            let insets = window.safeAreaInsets
            let next = ThreadWindowMetrics(
                width: window.bounds.width, height: window.bounds.height,
                safeLeft: insets.left, safeRight: insets.right, safeTop: insets.top, safeBottom: insets.bottom
            )
            DispatchQueue.main.async { [weak self] in self?.onChange?(next) }
        }
    }
}
#endif
