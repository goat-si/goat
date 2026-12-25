import Foundation

extension WorkspaceViewModel {
    /// Resolves the canonical machine ID for a bot or thread:
    /// 1) Exact `(botHost, threadID)` match (disambiguates duplicate thread IDs across hosts).
    /// 2) Unique known thread owner in `snapshot.threads` (e.g. a bot linking to a unique thread on another host).
    /// 3) Canonical machine ID matching `bot.machineID`.
    /// 4) Active machine fallback.
    public func resolvedMachineID(for bot: BotRosterItem, threadID: String? = nil) -> String? {
        let matchedBotMachineID = snapshot?.machines.first(where: { $0.id == bot.machineID })?.id
            ?? snapshot?.machines.first(where: { $0.name == bot.machineID })?.id

        if let threadID {
            let matchingThreads = snapshot?.threads.filter { $0.id == threadID } ?? []
            if let hostScoped = matchingThreads.first(where: { thread in
                if let matchedBotMachineID, thread.machineID == matchedBotMachineID {
                    return true
                }
                return thread.machineID == bot.machineID
            }), !hostScoped.machineID.isEmpty {
                return canonicalMachineID(for: hostScoped.machineID)
            }
            if matchingThreads.count == 1, !matchingThreads[0].machineID.isEmpty {
                return canonicalMachineID(for: matchingThreads[0].machineID)
            }
        }
        if let matchedBotMachineID {
            return matchedBotMachineID
        }
        return snapshot?.activeMachine?.id
    }

    /// Opens a newly launched thread only if the user did not switch tabs, active machine,
    /// or open another thread (including the same thread ID on a different host) while
    /// post-launch refresh calls were awaiting.
    @discardableResult
    public func openLaunchedThreadIfContextUnchanged(
        _ created: ThreadSummary,
        expectedTab: WorkspaceTab,
        expectedActiveMachineID: String?,
        expectedSelectedThreadID: String?,
        expectedSelectedThreadMachineID: String? = nil
    ) -> Bool {
        guard selectedTab == expectedTab,
              snapshot?.activeMachine?.id == expectedActiveMachineID,
              selectedThreadID == expectedSelectedThreadID,
              selectedThreadMachineID == expectedSelectedThreadMachineID else {
            return false
        }
        openThread(id: created.id, machineID: created.machineID)
        return true
    }

    public func resolvedThreadRoute(id: String, machineID: String? = nil) -> GoatRoute {
        let machine: String?
        if let explicit = machineID, !explicit.isEmpty {
            if let snapshot, !snapshot.machines.contains(where: { $0.id == explicit }) {
                if let threadMachineID = snapshot.threads.first(where: { $0.id == id })?.machineID,
                   snapshot.machines.contains(where: { $0.id == threadMachineID }) {
                    machine = threadMachineID
                } else if let byName = snapshot.machines.first(where: { $0.name == explicit }) {
                    machine = byName.id
                } else {
                    machine = explicit
                }
            } else {
                machine = explicit
            }
        } else {
            let parsedScope = HostScopedThreadID.parse(id)
            let inferred = snapshot?.threads.first(where: {
                $0.id == id || (parsedScope != nil && $0.machineID == parsedScope?.environmentID && HostScopedThreadID.rawThreadID(from: $0.id) == parsedScope?.threadID)
            })?.machineID
                ?? parsedScope?.environmentID
                ?? snapshot?.activeMachine?.id
            machine = inferred.map(canonicalMachineID(for:))
        }
        return GoatRoute.thread(.existing(GoatThreadRef(environmentId: machine ?? "", threadId: id)))
    }

    public func openThread(id: String, machineID: String? = nil) {
        if machineID?.isEmpty != false {
            // `resolvedThreadRoute` guesses a computer. A bot's conversation is looked up by the ID alone first.
            let unplaced = GoatThreadRef(environmentId: "", threadId: id)
            switch botThreadResolution(of: unplaced) {
            case .bot, .ambiguous:
                navigator.openThreadPreservingBotOrigin(.thread(.existing(unplaced)))
                return
            case .thread, .unknown: break
            }
        }
        // On iPhone inside `.goatBot`, push `.thread(...)` above `.goatBot` so `< Back` and swipe-back
        // return directly to the originating Bot Chat; elsewhere (and iPad split columns) use `selectDetail`.
        let route = resolvedThreadRoute(id: id, machineID: machineID)
        navigator.openThreadPreservingBotOrigin(route)
    }

    /// Removes the selected thread (and anything pushed above it) from the workspace stack.
    public func closeSelectedThread() {
        if let index = navigator.path.firstIndex(where: { $0.name == .thread }) {
            navigator.path.removeSubrange(index...)
        }
    }

    /// Removes the threads of computers that left the list, each with the pages opened from it. Threads on other computers stay.
    func closeThreads(onMachines removed: Set<String>) {
        var isClosing = false
        let kept = navigator.path.filter { route in
            if route.name == .thread { isClosing = route.threadRef.map { removed.contains($0.environmentId) } ?? false }
            return !isClosing
        }
        if kept.count != navigator.path.count { navigator.path = kept }
    }

    /// Opens Add Environment (RN `SettingsEnvironmentNew`, a card) with the route's intent. The page is drawn
    /// by the registration in `GoatAppDestinations`; without it (unit tests) only the pairing model is created.
    /// From a tab (the Machines sheet's Pair a machine, empty states) RN calls `openSettings`, which opens the page
    /// under the Settings tab (`BotsTabScreen.tsx:966`, `settings-navigation.ts:120-127`); inside Settings the card is
    /// pushed on the Settings stack.
    public func presentPairing(route: AddEnvironmentRoute = AddEnvironmentRoute()) {
        guard !isBlockedByCutover else { return }
        if activePairingViewModel == nil {
            activePairingViewModel = PairingViewModel(client: client, identity: identity, route: route)
        }
        guard navigator.canOpen(.settingsEnvironmentNew),
              navigator.path.last?.name != .settingsEnvironmentNew,
              let page = GoatRoute.settingsPageRoute(.settingsEnvironmentNew, GoatRouteParams(route.settingsParams))
        else { return }
        // From a tab RN calls openSettings (the Settings tab with this page); inside Settings or
        // on top of a pushed Settings page (e.g. Library -> G -> Devices -> + Pair), push onto the stack.
        if navigator.isSettingsOpen || navigator.path.last?.name.isSettingsPage == true {
            navigator.navigate(page)
        } else {
            navigator.openSettings(page)
        }
    }

    public func dismissPairing() {
        activePairingViewModel = nil
    }

    internal func canonicalMachineID(for candidate: String) -> String {
        guard let machines = snapshot?.machines else { return candidate }
        if machines.contains(where: { $0.id == candidate }) {
            return candidate
        }
        if let matchedByName = machines.first(where: { $0.name == candidate }) {
            return matchedByName.id
        }
        return candidate
    }

    /// The thread on screen, whether its route names it by the plain id or with its machine.
    func isOpenThread(_ thread: ThreadSummary) -> Bool {
        guard let open = selectedThreadRef else { return false }
        if open.threadId == thread.id, open.environmentId.isEmpty || open.environmentId == thread.machineID { return true }
        guard HostScopedThreadID.rawThreadID(from: open.threadId) == HostScopedThreadID.rawThreadID(from: thread.id) else { return false }
        let machine = HostScopedThreadID.parse(open.threadId)?.environmentID ?? open.environmentId
        return machine.isEmpty || canonicalMachineID(for: machine) == canonicalMachineID(for: thread.machineID)
    }
}
