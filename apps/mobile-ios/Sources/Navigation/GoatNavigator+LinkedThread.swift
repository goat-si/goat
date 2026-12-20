import Foundation

extension GoatNavigator {
    /// Opens a thread linked from inside a thread (RN `linkedThreadStep`, `lib/android-workspace-navigation.ts:24-57`):
    /// stays when it is already the open thread, goes back when it is the page right below, and pushes it otherwise, so
    /// Back returns to the thread the link was in.
    @discardableResult
    public func openLinkedThread(_ ref: GoatThreadRef) -> Bool {
        let target = GoatRoute.thread(.existing(ref))
        if path.last == target { return true }
        if path.count >= 2, path[path.count - 2] == target {
            path.removeLast()
            return true
        }
        return navigate(target)
    }
}
