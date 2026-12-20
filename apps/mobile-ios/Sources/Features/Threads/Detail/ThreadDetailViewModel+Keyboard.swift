import Foundation

/// RN `collapseComposer` (`ThreadDetailScreen.tsx:1366-1369`): the composer gives up the keyboard when the person taps the
/// feed, submits a pending approval or question card, or sends (then the feed scrolls to the end).
extension ThreadDetailViewModel {
    public func requestKeyboardDismissal() {
        keyboardDismissRequests &+= 1
    }

    /// A feed tap (RN `collapseComposer`, `ThreadDetailScreen.tsx:1368-1371`): blurs the composer editor only.
    public func requestComposerBlur() {
        composerBlurRequests &+= 1
    }

    /// RN `composerSlotHidden` (`ThreadDetailScreen.tsx:944-947`): a question without a pending approval hides the composer.
    public var isComposerSlotHidden: Bool {
        ThreadComposerSlot.isHidden(messages: messages)
    }
}
