import SwiftUI

/// The feed's states that have no scroll view (loading, failed, empty). With the keyboard up and a pending card the
/// feed's room can shrink below their natural height (P18B-06).
struct ThreadFeedNonScrollingContent<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        content()
    }
}
