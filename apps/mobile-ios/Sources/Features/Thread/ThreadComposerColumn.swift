import SwiftUI

/// RN `derivePendingUserInputMaxHeight` (`pendingUserInputLayout.ts:1-28`): the pending approval and question cards
/// get at most 560 pt and at least 160 pt of the height left after keyboard, header and composer, less a 12 pt gap,
/// and scroll inside that (`ThreadDetailScreen.tsx:1030-1046, 1689, 1834`).
enum ThreadPendingRequestsLayout {
    static let maxHeight: CGFloat = 560
    static let minHeight: CGFloat = 160
    static let verticalGap: CGFloat = 12

    /// `available` is the column's height, which the safe area has already cut by the keyboard and the header.
    static func rnMaxHeight(available: CGFloat, composerHeight: CGFloat) -> CGFloat {
        min(maxHeight, max(minHeight, available - max(0, composerHeight) - verticalGap))
    }

    /// RN's cap, never taller than the room above the composer. RN floats its composer over the cards; here they
    /// share one column, so the 160 pt floor must not push the composer under the keyboard on a short screen.
    static func cap(available: CGFloat, composerHeight: CGFloat) -> CGFloat {
        min(rnMaxHeight(available: available, composerHeight: composerHeight), max(0, available - max(0, composerHeight)))
    }
}

/// The thread screen's column: the feed, the pending approval and question cards, and the composer, top to bottom.
/// The composer keeps its own height, the cards scroll inside `ThreadPendingRequestsLayout.cap`, the feed takes the rest.
struct ThreadComposerColumn<Feed: View, Pending: View, Composer: View>: View {
    @ViewBuilder let feed: () -> Feed
    @ViewBuilder let pending: () -> Pending
    @ViewBuilder let composer: () -> Composer

    @State private var columnHeight: CGFloat = 0
    @State private var composerHeight: CGFloat = 0
    @State private var pendingContentHeight: CGFloat = 0

    var body: some View {
        VStack(spacing: 0) {
            feed()
                .frame(maxHeight: .infinity)
            ScrollView(.vertical) {
                VStack(spacing: 0) { pending() }
                    .frame(maxWidth: .infinity)
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { pendingContentHeight = $0 }
            }
            .scrollBounceBehavior(.basedOnSize)
            .frame(height: min(pendingContentHeight, ThreadPendingRequestsLayout.cap(available: columnHeight, composerHeight: composerHeight)))
            VStack(spacing: 0) { composer() }
                .fixedSize(horizontal: false, vertical: true)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { composerHeight = $0 }
        }
        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { columnHeight = $0 }
    }
}
