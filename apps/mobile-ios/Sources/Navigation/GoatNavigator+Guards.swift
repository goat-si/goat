import Foundation

/// A page that has unsaved text. `mayLeave` stores it, and is false when that failed and the page has to stay.
struct GoatLeaveCheck {
    let route: GoatRoute
    weak var owner: AnyObject?
    let mayLeave: @MainActor () -> Bool
}

extension GoatNavigator {
    /// Asks `mayLeave` before any navigation takes this page away: a notification, a link, another tab, or another page in the
    /// detail column of an iPad. It lasts as long as `owner` does.
    func askBeforeLeaving(_ route: GoatRoute, owner: AnyObject, mayLeave: @escaping @MainActor () -> Bool) {
        leaveChecks.removeAll { $0.owner == nil || $0.owner === owner }
        leaveChecks.append(GoatLeaveCheck(route: route, owner: owner, mayLeave: mayLeave))
    }

    private func mustStay(_ route: GoatRoute) -> Bool {
        if removalGuard?(route) == true { return true }
        // Every page of this route is asked, so each one stores its text.
        return !leaveChecks.filter { $0.owner != nil && $0.route == route }.map { $0.mayLeave() }.allSatisfy { $0 }
    }

    /// Every route on screen: the root path, then each presented layer's root and its pushed stack.
    static func routesOnScreen(path: [GoatRoute], presentations: [GoatPresentedLayer]) -> [GoatRoute] {
        path + presentations.flatMap { [$0.root] + $0.path }
    }

    /// True when going from the old state to the proposed one would drop a route that has to stay: the removal guard holds it, or
    /// its unsaved text could not be stored.
    func removesGuardedRoute(
        path newPath: [GoatRoute],
        presentations newPresentations: [GoatPresentedLayer],
        from oldPath: [GoatRoute],
        _ oldPresentations: [GoatPresentedLayer]
    ) -> Bool {
        guard removalGuard != nil || !leaveChecks.isEmpty else { return false }
        var after = Self.routesOnScreen(path: newPath, presentations: newPresentations)
        var removed: [GoatRoute] = []
        for route in Self.routesOnScreen(path: oldPath, presentations: oldPresentations) {
            if let index = after.firstIndex(of: route) { after.remove(at: index) } else { removed.append(route) }
        }
        return removed.contains { mustStay($0) }
    }

    /// Whether the topmost presented layer holds a guarded route (its sheet must not swipe away).
    public var presentationHoldsGuardedRoute: Bool {
        guard let removalGuard, let top = presentations.last else { return false }
        return ([top.root] + top.path).contains { removalGuard($0) }
    }

    /// RN prompt links (`usePromptLinkResolver.ts`): hands the link to the installed handler, or keeps it until
    /// one is installed (a cold launch opens the URL before the new-task flow registers).
    @discardableResult
    public func openPromptLink(_ link: Result<NewThreadLink, PromptLinkError>) -> Bool {
        if let promptLinkHandler {
            promptLinkHandler(link)
        } else {
            pendingPromptLink = link
        }
        return true
    }

    func deliverPendingPromptLink() {
        guard let promptLinkHandler, let link = pendingPromptLink else { return }
        pendingPromptLink = nil
        promptLinkHandler(link)
    }
}
