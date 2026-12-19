import Foundation

/// RN `collapseComposer` (`ThreadDetailScreen.tsx:1366-1369`): the composer gives up the keyboard when the person taps the
/// feed, submits a pending approval or question card, or sends (then the feed scrolls to the end).
extension ThreadDetailViewModel {
    public func requestKeyboardDismissal() {
        keyboardDismissRequests &+= 1
    }
}
