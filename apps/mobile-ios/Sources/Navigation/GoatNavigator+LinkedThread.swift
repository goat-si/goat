import Foundation

extension GoatNavigator {
    /// Opens a thread linked from inside a thread (RN `linkedThreadStep`, `lib/android-workspace-navigation.ts:24-57`):
    /// stays when it is already the open thread, goes back when it is the page right below, and pushes it otherwise, so
    /// Back returns to the thread the link was in.
    ///
    /// The link may be in a sheet a screen presented by itself, such as a subagent's transcript, which closes first.
    @discardableResult
    public func openLinkedThread(_ ref: GoatThreadRef) -> Bool {
        aboveLocalSheets { $0.showLinkedThread(ref) }
    }

    private func showLinkedThread(_ ref: GoatThreadRef) -> Bool {
        let target = GoatRoute.thread(.existing(ref))
        if let opened = openBotChat(insteadOf: target, .linked) { return opened }
        if path.last == target { return true }
        if path.count >= 2, path[path.count - 2] == target {
            path.removeLast()
            return true
        }
        return navigate(target)
    }
}
