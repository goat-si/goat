import Foundation

extension GoatNavigator {
    /// RN leaveSettingsPage (settings-navigation.ts:125-136): a Settings page that finished its job. With columns
    /// and the page first beside the Settings list, the fallback page replaces it so the detail column is not left
    /// empty; otherwise it goes back.
    public func leaveSettingsPage(fallback: GoatRouteName) {
        if usesColumns, isSettingsOpen, presentations.isEmpty, path.count == 1,
           let page = GoatRoute.settingsPageRoute(fallback), canOpen(fallback) {
            openSettings(page)
        } else {
            goBack()
        }
    }

    /// Leaves the pairing form after Done or a finished hub pairing: RN `handlePenDone` and the hub finish
    /// (`ConnectionsNewRouteScreen.tsx:535-541`, `:750-756`) call `leaveSettingsPage` from the route that drew the form.
    /// The `Pair` and `ConnectionsNew` sheets sit over the current screen (`Stack.tsx:1084-1107`), so going back
    /// closes the sheet and leaves the tab as it was. With columns and the Settings list right below the sheet, RN
    /// resets to Settings > Environments. Add Environment as a Settings card goes back to the Settings list.
    public func leavePairing() {
        if let last = presentations.indices.last {
            let layer = presentations[last]
            if let top = layer.path.last {
                // A card pushed inside a sheet has no Settings list right below it: back.
                if top.name == .settingsEnvironmentNew { goBack() }
                return
            }
            guard layer.root.name.isPairingSheet else { return }
            let listBelow = usesColumns && isSettingsOpen && presentations.count == 1 && path.isEmpty
            presentations.removeLast()
            if listBelow, canOpen(.settingsEnvironments), let page = GoatRoute.settingsPageRoute(.settingsEnvironments) {
                openSettings(page)
            }
            return
        }
        if path.last?.name == .settingsEnvironmentNew {
            leaveSettingsPage(fallback: .settingsEnvironments)
        }
    }

    /// RN `pairingFormLinkAction` (`appLinking.ts:185-205`): a pairing link that arrives while a pairing form is the
    /// open route replaces that form's params and opens nothing new. Returns `false` when the link is not a pairing
    /// link or no pairing form is open, so the caller opens it as usual.
    func deliverPairingLink(_ link: GoatDeepLink) -> Bool {
        let linked: GoatRoute
        switch link {
        case .route(let route), .settingsPage(let route): linked = route
        default: return false
        }
        guard linked.name.isPairingForm, var params = linked.pairingParams else { return false }
        // RN adds `linkDelivery` so the same invite delivered again still refills the form.
        PairingLinkDelivery.count += 1
        params.values["linkDelivery"] = String(PairingLinkDelivery.count)
        if let last = presentations.indices.last {
            let layer = presentations[last]
            let open = layer.path.last ?? layer.root
            guard open.name.isPairingForm, let replaced = open.withPairingParams(params) else { return false }
            if layer.path.isEmpty {
                // Same layer, new params: the sheet stays presented and its form restarts with the link.
                presentations[last].root = replaced
            } else {
                presentations[last].path[layer.path.count - 1] = replaced
            }
            return true
        }
        guard let open = path.last, open.name.isPairingForm, let replaced = open.withPairingParams(params) else { return false }
        path[path.count - 1] = replaced
        return true
    }
}

/// RN `pairingFormLinkDelivery` (`appLinking.ts:183`).
@MainActor
enum PairingLinkDelivery {
    static var count = 0
}

extension AddEnvironmentView {
    enum LeaveControl: Equatable { case back, close }

    static func leaveControl(presentation: Presentation, penPairingActive: Bool) -> LeaveControl? {
        switch presentation {
        case .formSheet: .close
        case .card: penPairingActive ? .back : nil
        }
    }
}

extension GoatRouteName {
    /// The routes that draw the pairing form (RN `ConnectionsNewRouteScreen`).
    var isPairingForm: Bool { isPairingSheet || self == .settingsEnvironmentNew }

    /// RN `Pair` and `ConnectionsNew`: the pairing form as a sheet over the current screen.
    var isPairingSheet: Bool { self == .pair || self == .connectionsNew }
}

extension GoatRoute {
    /// The params of a pairing-form route.
    var pairingParams: GoatRouteParams? {
        switch self {
        case .pair(let params), .connectionsNew(let params): params
        case .settingsPage(.settingsEnvironmentNew, let params): params
        default: nil
        }
    }

    /// The same pairing form with other params.
    func withPairingParams(_ params: GoatRouteParams) -> GoatRoute? {
        switch name {
        case .pair: .pair(params)
        case .connectionsNew: .connectionsNew(params)
        case .settingsEnvironmentNew: .settingsPage(.settingsEnvironmentNew, params)
        default: nil
        }
    }
}

extension GoatRouteParams {
    /// RN `withoutPairingTarget` (`appLinking.ts:145-165`): a link never chooses what the pairing form replaces or
    /// routes for. It drops `routeFor`, `preferRoute`, `intent` and `replaceEnvironmentId` and opens the form to add a
    /// server, keeping the rest (the OS camera's `pen` invite).
    static func pairingLink(_ query: [String: String]) -> GoatRouteParams {
        var values = query
        for key in ["routeFor", "preferRoute", "intent", "replaceEnvironmentId"] {
            values[key] = nil
        }
        values["intent"] = "add-server"
        return GoatRouteParams(values)
    }
}
