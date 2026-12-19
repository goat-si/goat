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
    /// `topReserve` is room kept above the card (the floating control the thread chrome lane lifts to the card's top
    /// edge), so the card's top minus that reserve stays below the header.
    static func cap(available: CGFloat, composerHeight: CGFloat, topReserve: CGFloat = 0) -> CGFloat {
        let reserve = max(0, topReserve)
        let room = max(0, available - max(0, composerHeight) - reserve)
        return min(rnMaxHeight(available: available - reserve, composerHeight: composerHeight), room)
    }
}

extension View {
    /// RN `ComposerSlot` with `hidden` (`ComposerSlot.tsx:31-43`): display none, still mounted. Zero height (so the card
    /// cap counts the composer as 0), no drawing, no touches and nothing for VoiceOver, its '@' and '/' menus included.
    func threadComposerSlotHidden(_ hidden: Bool) -> some View {
        frame(height: hidden ? 0 : nil, alignment: .top)
            // Clipped only while hidden: the shown bar's '@' and '/' menus draw above its bounds and must keep their
            // drawing and touches. A shape (not an if) keeps the bar mounted when the slot toggles.
            .clipShape(ThreadComposerSlotClip(hidden: hidden))
            .opacity(hidden ? 0 : 1)
            .allowsHitTesting(!hidden)
            .disabled(hidden)
            .accessibilityHidden(hidden)
    }
}

/// The hidden slot's clip; unbounded while the slot is shown.
struct ThreadComposerSlotClip: Shape {
    var hidden: Bool

    func path(in rect: CGRect) -> Path {
        Path(hidden ? rect : rect.insetBy(dx: -100_000, dy: -100_000))
    }
}

/// RN `composerSlotHidden` (`ThreadDetailScreen.tsx:944-947`): whether the thread screen draws its composer.
enum ThreadComposerSlot {
    /// Hidden while a user-input question is pending (its card takes the answer); an approval alone keeps the composer
    /// for 'Decline with a message'.
    static func isHidden(messages: [ThreadMessageItem]) -> Bool {
        !ThreadPendingRequests.questions(in: messages).isEmpty
    }
}

/// The thread screen's column: the feed, the pending approval and question cards, and the composer, top to bottom.
/// The composer keeps its own height, the cards scroll inside `ThreadPendingRequestsLayout.cap`, the feed takes the rest.
/// The cap is taken from the height the column is offered, never from the column's own size: when the composer grows
/// after the cards were sized (an '@' or '/' menu opening), the stack briefly overflows, and measuring that overflow
/// would keep the cards' slot as tall as before and push the composer under the keyboard.
struct ThreadComposerColumn<Feed: View, Pending: View, Composer: View>: View {
    @ViewBuilder let feed: () -> Feed
    @ViewBuilder let pending: () -> Pending
    @ViewBuilder let composer: () -> Composer
    /// Room above the pending card for the floating control (set by the thread chrome lane when it moves the band to
    /// the card's top edge).
    var pendingTopReserve: CGFloat = 0

    @State private var composerHeight: CGFloat = 0
    @State private var pendingContentHeight: CGFloat = 0

    var body: some View {
        GeometryReader { proxy in
            VStack(spacing: 0) {
                feed()
                    .frame(maxHeight: .infinity)
                ScrollView(.vertical) {
                    ScrollViewReader { reader in
                        VStack(spacing: 0) { pending() }
                            .frame(maxWidth: .infinity)
                            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { pendingContentHeight = $0 }
                            // A card's focused field asks the slot to bring it (and its Submit) into view.
                            .environment(\.pendingSlotScroller, PendingSlotScroller { id, anchor in reader.scrollTo(id, anchor: anchor) })
                    }
                }
                .scrollBounceBehavior(.basedOnSize)
                .frame(height: min(
                    pendingContentHeight,
                    ThreadPendingRequestsLayout.cap(
                        available: proxy.size.height, composerHeight: composerHeight, topReserve: pendingTopReserve
                    )
                ))
                // P17D-04: the cards never draw outside the slot, so with the keyboard up a card scrolled to its
                // focused answer stays below the header and the floating band's reserve. The feed above is clipped
                // by the thread chrome lane (S6), which places the band.
                .clipped()
                VStack(spacing: 0) { composer() }
                    .fixedSize(horizontal: false, vertical: true)
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { composerHeight = $0 }
            }
            .frame(width: proxy.size.width, height: proxy.size.height, alignment: .bottom)
        }
    }
}

/// Scrolls the pending card slot to a view id (a focused card field's Submit button).
struct PendingSlotScroller {
    let scrollTo: @MainActor (_ id: AnyHashable, _ anchor: UnitPoint) -> Void
}

private struct PendingSlotScrollerKey: EnvironmentKey {
    static let defaultValue: PendingSlotScroller? = nil
}

extension EnvironmentValues {
    var pendingSlotScroller: PendingSlotScroller? {
        get { self[PendingSlotScrollerKey.self] }
        set { self[PendingSlotScrollerKey.self] = newValue }
    }
}
