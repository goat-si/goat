import Foundation

extension GoatNavigator {
    /// Every route on screen: the root path, then each presented layer's root and its pushed stack.
    static func routesOnScreen(path: [GoatRoute], presentations: [GoatPresentedLayer]) -> [GoatRoute] {
        path + presentations.flatMap { [$0.root] + $0.path }
    }

    /// True when going from the old state to the proposed one would drop a route the removal guard holds.
    func removesGuardedRoute(
        path newPath: [GoatRoute],
        presentations newPresentations: [GoatPresentedLayer],
        from oldPath: [GoatRoute],
        _ oldPresentations: [GoatPresentedLayer]
    ) -> Bool {
        guard let removalGuard else { return false }
        let before = Self.routesOnScreen(path: oldPath, presentations: oldPresentations)
        let guarded = before.filter { removalGuard($0) }
        guard !guarded.isEmpty else { return false }
        var after = Self.routesOnScreen(path: newPath, presentations: newPresentations)
        for route in guarded {
            guard let index = after.firstIndex(of: route) else { return true }
            after.remove(at: index)
        }
        return false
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
