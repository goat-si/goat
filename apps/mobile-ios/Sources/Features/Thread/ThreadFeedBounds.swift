import SwiftUI

/// The feed's states that have no scroll view (loading, failed, empty). With the keyboard up and a pending card the
/// feed's room can shrink below their natural height (P18B-06). RN shows them inside the feed's list, which clips them
/// (`ThreadFeed.tsx:737-753,965-984`), so here they are clipped to the feed's room and never draw over the card title
/// or the header.
struct ThreadFeedNonScrollingContent<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        content()
            // A minimum of zero makes the frame take the room offered even when the content is taller, so the clip
            // follows the feed's room and not the content.
            .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity)
            .clipped()
    }
}
