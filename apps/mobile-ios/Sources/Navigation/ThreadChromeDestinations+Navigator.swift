import Foundation

@MainActor
private enum ThreadSideChatInFlightGate {
    static var startingThreadIDs: Set<String> = []
    static var archivingThreadIDs: Set<String> = []
    static var deletingThreadIDs: Set<String> = []
    static var backingThreadIDs: Set<String> = []
    static var followingThreadIDs: Set<String> = []
}

@MainActor
struct ThreadChromeSideChatActions {
    let openSideChat: (() -> Void)?
    /// A new one, also when the thread has side chats.
    var newSideChat: (() -> Void)?
    let backToMainThread: (() -> Void)?
    let archiveSideChat: (() -> Void)?
    let deleteSideChat: (() -> Void)?
}

extension ThreadChromeDestinations {
    /// The thread chrome's destinations through the shell navigator. Each one exists only while its route has a
    /// registered screen, so a control appears the moment its lane registers the route (no dead buttons).
    ///
    /// Git's quick action, pull and default-branch confirmation come from the Git lane's `ThreadGitChromeBridge`
    /// (RN `ThreadGitControls.tsx:236-303`); View PR opens the in-app `.pullRequest` route once the chrome names
    /// the thread's project (`resolved(projectId:)`, RN `useOpenPullRequest`).
    /// Side chat (`openSideChat`, `backToMainThread`, `archiveSideChat`), Computer Use history (`openComputerUseHistory`),
    /// and bot follow controls (`followThread`, `stopFollowing`) route through `GoatCoreClientProtocol` + `navigator`
    /// whenever the supporting client capability and route exist.
    @MainActor
    static func routed(
        through navigator: GoatNavigator,
        thread ref: GoatThreadRef,
        client: (any GoatCoreClientProtocol)? = nil,
        openFilesInspector: (() -> Void)? = nil,
        startNewTask: (() -> Void)?? = .none,
        sideChatParentThreadID: String? = nil,
        mergeBackTarget: ThreadMergeBackTarget? = nil,
        openHistorySearch: ((String) -> Void)? = nil,
        onAlert: (@MainActor (ThreadChromeAlert) -> Void)? = nil
    ) -> ThreadChromeDestinations {
        /// A control exists only while a screen draws its exact route (a partial registration may refuse it).
        func when(_ route: GoatRoute) -> (() -> Void)? {
            navigator.registry.canDraw(route) ? { navigator.navigate(route) } : nil
        }
        // RN: Terminal without an id shows the thread's running terminal (ThreadTerminalRouteScreen.tsx:123-137);
        // `.new` is that id-less route. "Open new terminal" allocates the next id (ThreadRouteScreen.tsx:854-870).
        let terminalOpen = navigator.registry.canDraw(.threadTerminal(ref, terminal: .new))
        let draft = GoatRoute.thread(.draft(GoatThreadDraft()))
        let git = client.map { ThreadGitChromeBridge.actions(for: ref, projectId: nil, navigator: navigator, client: $0) }
        let sideChat = client.map {
            routedSideChatActions(
                through: navigator,
                thread: ref,
                client: $0,
                sideChatParentThreadID: sideChatParentThreadID,
                onAlert: onAlert
            )
        }
        let mergeBack = client.flatMap { client in
            mergeBackTarget.flatMap { target in
                routedMergeBack(through: navigator, thread: ref, client: client, target: target)
            }
        }
        let openChangeRequestInProject: ((String, String) -> Bool)? = client.flatMap { client in
            navigator.canOpen(.pullRequest) ? { url, projectId in
                let actions = ThreadGitChromeBridge.actions(for: ref, projectId: projectId, navigator: navigator, client: client)
                return actions.openChangeRequest?(url) ?? false
            } : nil
        }
        let computerUseHistory: (() -> Void)? = client.flatMap { client in
            routedComputerUseHistory(through: navigator, thread: ref, client: client)
        }
        let followActions = client.map {
            routedBotFollowActions(through: navigator, thread: ref, client: $0, onAlert: onAlert)
        }
        var destinations = ThreadChromeDestinations(
            openReview: when(.threadReview(ref)),
            openGitOverview: when(.gitOverview(ref)),
            // RN `openFiles`: the files inspector when the layout has one (iPad split view), else push Files
            // (`ThreadGitControls.tsx:305-313`). The shell passes `openFilesInspector` once it has that column.
            openFiles: openFilesInspector ?? when(.threadFiles(GoatFilesContext(ref))),
            openTerminal: terminalOpen ? { terminalID in
                navigator.navigate(.threadTerminal(ref, terminal: terminalID.map { .existing(terminalId: $0) } ?? .new))
            } : nil,
            openNewTerminal: terminalOpen ? { listed in
                let id = nextOpenTerminalId(listed: listed, active: nil)
                navigator.navigate(.threadTerminal(ref, terminal: .existing(terminalId: id)))
            } : nil,
            runProjectScript: terminalOpen ? { scriptID in
                navigator.navigate(.threadTerminal(ref, terminal: .projectScript(scriptId: scriptID)))
            } : nil,
            pullBranch: git?.pullBranch,
            runGitAction: git?.runGitAction,
            confirmGitAction: git?.confirmGitAction,
            mergeBack: mergeBack,
            openSideChat: sideChat?.openSideChat,
            backToMainThread: sideChat?.backToMainThread,
            archiveSideChat: sideChat?.archiveSideChat,
            deleteSideChat: sideChat?.deleteSideChat,
            openComputerUseHistory: computerUseHistory,
            followThread: followActions?.followThread,
            stopFollowing: followActions?.stopFollowing,
            startNewTask: startNewTask ?? (
                navigator.registry.canDraw(draft)
                    ? { navigator.selectDetail(.thread(.draft(GoatThreadDraft()))) }
                    : nil
            ),
            openHistorySearch: openHistorySearch,
            openChangeRequestInProject: openChangeRequestInProject,
            // RN opens the linked thread on the machine the thread resolved to, going back when it is the page below
            // (`useOpenLinkedThread.ts:20-34`). Checked by name: drawing `.thread` builds the thread screen, which builds
            // these destinations again.
            openThread: navigator.canOpen(.thread) ? { threadId, environmentID in
                let machine = environmentID.isEmpty ? ref.environmentId : environmentID
                navigator.openLinkedThread(GoatThreadRef(environmentId: machine, threadId: threadId))
            } : nil
        )
        // RN floating control (ThreadDetailScreen.tsx:1632-1665). The live surfaces are checked by name, as their
        // own actions do (LiveSurfaceActions): drawing them claims a launch focus.
        let live = LiveSurfaceActions(thread: ref, navigator: navigator)
        destinations.gitActionsThread = ref
        // P17B-08: the header's View PR falls back to the browser as the Git sheet does (#6747).
        destinations.openChangeRequestWithFallback = client.map { client in
            { url, projectId, openExternalURL in
                let actions = ThreadGitChromeBridge.actions(
                    for: ref, projectId: projectId, navigator: navigator, client: client,
                    openExternalURL: { openExternalURL($0) }
                )
                return actions.openChangeRequest?(url) ?? false
            }
        }
        destinations.floating = ThreadFloatingControlDestinations(
            openDevicePreview: live.canOpenDevicePreview ? { environmentID in
                LiveSurfaceActions(thread: onMachine(ref, environmentID), navigator: navigator).openDevicePreview()
            } : nil,
            openBrowserPreview: live.canOpenBrowserPreview ? { environmentID in
                LiveSurfaceActions(thread: onMachine(ref, environmentID), navigator: navigator).openBrowserPreview()
            } : nil,
            openAgents: onResolvedMachine(ref, navigator: navigator) { .threadAgents($0) },
            openBackgroundWork: onResolvedMachine(ref, navigator: navigator) { .threadBackgroundWork($0) }
        )
        return destinations
    }

    /// Side-chat header actions (`Open side chat`, `Back to main thread`, `Archive side chat`) matching RN
    /// `useSideChatHeader.ts:53-118` and `useSideChatCommand.ts:178-326`.
    @MainActor
    static func routedSideChatActions(
        through navigator: GoatNavigator,
        thread ref: GoatThreadRef,
        client: any GoatCoreClientProtocol,
        sideChatParentThreadID: String? = nil,
        onAlert: (@MainActor (ThreadChromeAlert) -> Void)? = nil
    ) -> ThreadChromeSideChatActions {
        guard navigator.canOpen(.thread) else {
            return ThreadChromeSideChatActions(openSideChat: nil, backToMainThread: nil, archiveSideChat: nil, deleteSideChat: nil)
        }
        let clientThreadID = resolvedClientThreadID(ref: ref, client: client)

        func navigateToParent(_ rawParentID: String) {
            let trimmed = rawParentID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else {
                if navigator.path.count > 1 { navigator.goBack() }
                return
            }
            let parentRef = resolvedLinkedThreadRef(
                targetThreadID: trimmed,
                currentRef: ref,
                navigator: navigator
            )
            let targetRoute = GoatRoute.thread(.existing(parentRef))
            if navigator.path.last == targetRoute { return }
            let placement: BotChatPlacement = isViewingThread(ref, in: navigator) ? .replacingTop : .linked
            if navigator.openBotChat(insteadOf: targetRoute, placement) != nil { return }
            if navigator.path.count >= 2, navigator.path[navigator.path.count - 2] == targetRoute {
                navigator.path.removeLast()
                return
            }
            // RN `useSideChatHeader.ts:61-65`: replace the side chat in place when its parent is not
            // right below on the stack (deep link / split view), so Back never reopens an exited or
            // archived side chat.
            if isViewingThread(ref, in: navigator), navigator.registry.canDraw(targetRoute) {
                navigator.path[navigator.path.count - 1] = targetRoute
                return
            }
            navigator.openLinkedThread(parentRef)
        }

        func open(_ find: @escaping @MainActor () async throws -> ThreadSummary) {
            guard ThreadSideChatInFlightGate.startingThreadIDs.insert(clientThreadID).inserted else { return }
            let startedOnStack = isViewingThread(ref, in: navigator)
            Task { @MainActor in
                defer { ThreadSideChatInFlightGate.startingThreadIDs.remove(clientThreadID) }
                do {
                    let child = try await find()
                    guard canCompleteNavigation(for: ref, startedOnStack: startedOnStack, in: navigator) else { return }
                    let targetMachine = child.machineID.isEmpty ? ref.environmentId : child.machineID
                    navigator.openLinkedThread(GoatThreadRef(environmentId: targetMachine, threadId: child.id))
                } catch is CancellationError {
                    return
                } catch {
                    onAlert?(ThreadChromeAlert(
                        title: GoatL10n.sourceText("Side chat not started"),
                        message: error.localizedDescription
                    ))
                }
            }
        }

        let openSideChat: () -> Void = { open { try await client.openSideChat(threadID: clientThreadID) } }

        let backToMainThread: () -> Void = {
            if let knownParent = sideChatParentThreadID?.trimmingCharacters(in: .whitespacesAndNewlines),
               !knownParent.isEmpty
            {
                navigateToParent(knownParent)
                return
            }
            guard ThreadSideChatInFlightGate.backingThreadIDs.insert(clientThreadID).inserted else { return }
            let startedOnStack = isViewingThread(ref, in: navigator)
            Task { @MainActor in
                defer { ThreadSideChatInFlightGate.backingThreadIDs.remove(clientThreadID) }
                let machineID = ref.environmentId.isEmpty ? nil : ref.environmentId
                let detail = try? await client.loadThreadDetail(threadID: clientThreadID, machineID: machineID)
                guard canCompleteNavigation(for: ref, startedOnStack: startedOnStack, in: navigator) else { return }
                if let parentID = detail?.summary.sideChatOfThreadID?.trimmingCharacters(in: .whitespacesAndNewlines),
                   !parentID.isEmpty
                {
                    navigateToParent(parentID)
                } else if navigator.path.count > 1 {
                    navigator.goBack()
                }
            }
        }

        let archiveSideChat: () -> Void = {
            guard ThreadSideChatInFlightGate.archivingThreadIDs.insert(clientThreadID).inserted else { return }
            let startedOnStack = isViewingThread(ref, in: navigator)
            Task { @MainActor in
                defer { ThreadSideChatInFlightGate.archivingThreadIDs.remove(clientThreadID) }
                do {
                    let archived = try await client.setThreadArchived(threadID: clientThreadID, isArchived: true)
                    guard canCompleteNavigation(for: ref, startedOnStack: startedOnStack, in: navigator) else { return }
                    let preloaded = sideChatParentThreadID?.trimmingCharacters(in: .whitespacesAndNewlines)
                    let resolvedParent = (preloaded?.isEmpty == false ? preloaded : nil)
                        ?? archived.sideChatOfThreadID?.trimmingCharacters(in: .whitespacesAndNewlines)
                    if let resolvedParent, !resolvedParent.isEmpty {
                        navigateToParent(resolvedParent)
                    } else {
                        backToMainThread()
                    }
                } catch is CancellationError {
                    return
                } catch {
                    onAlert?(ThreadChromeAlert(
                        title: GoatL10n.sourceText("Could not archive side chat"),
                        message: error.localizedDescription
                    ))
                }
            }
        }

        let deleteSideChat: () -> Void = {
            guard ThreadSideChatInFlightGate.deletingThreadIDs.insert(clientThreadID).inserted else { return }
            let startedOnStack = isViewingThread(ref, in: navigator)
            Task { @MainActor in
                defer { ThreadSideChatInFlightGate.deletingThreadIDs.remove(clientThreadID) }
                do {
                    try await client.deleteThread(threadID: clientThreadID)
                    guard canCompleteNavigation(for: ref, startedOnStack: startedOnStack, in: navigator) else { return }
                    let preloaded = sideChatParentThreadID?.trimmingCharacters(in: .whitespacesAndNewlines)
                    if let preloaded, !preloaded.isEmpty {
                        navigateToParent(preloaded)
                    } else {
                        backToMainThread()
                    }
                } catch is CancellationError {
                    return
                } catch {
                    onAlert?(ThreadChromeAlert(
                        title: GoatL10n.sourceText("Could not delete side chat", ko: "사이드 채팅을 삭제할 수 없었어요"),
                        message: error.localizedDescription
                    ))
                }
            }
        }

        return ThreadChromeSideChatActions(
            openSideChat: openSideChat,
            newSideChat: { open { try await client.startSideChat(threadID: clientThreadID, prompt: "") } },
            backToMainThread: backToMainThread,
            archiveSideChat: archiveSideChat,
            deleteSideChat: deleteSideChat
        )
    }

    /// Merges a forked worktree thread back into its origin thread (`ThreadGitChromeBridge.actions(...).mergeBack`,
    /// RN `ThreadRouteScreen.tsx:530-557`) and selects the target thread on success.
    @MainActor
    static func routedMergeBack(
        through navigator: GoatNavigator,
        thread ref: GoatThreadRef,
        client: any GoatCoreClientProtocol,
        target: ThreadMergeBackTarget
    ) -> (() -> Void)? {
        guard client is any GoatThreadOpsControlClientProtocol else { return nil }
        return {
            guard !ThreadGitActionFeedbackStore.shared.isRunning(for: ref) else { return }
            let startedOnStack = isViewingThread(ref, in: navigator)
            let actions = ThreadGitChromeBridge.actions(
                for: ref,
                projectId: nil,
                navigator: navigator,
                client: client,
                onStatusDidChange: {
                    guard navigator.canOpen(.thread),
                          canCompleteNavigation(for: ref, startedOnStack: startedOnStack, in: navigator)
                    else { return }
                    let targetRef = resolvedLinkedThreadRef(
                        targetThreadID: target.targetThreadID,
                        currentRef: ref,
                        navigator: navigator
                    )
                    _ = navigator.selectDetail(.thread(.existing(targetRef)))
                }
            )
            actions.mergeBack?(target)
        }
    }

    /// Routes "Computer use history" (`openComputerUseHistory`) to the thread-scoped
    /// `SettingsComputerUseAndSkillsView` when the client supports `GoatSecondarySettingsClientProtocol`
    /// and the Settings destination is registered.
    @MainActor
    static func routedComputerUseHistory(
        through navigator: GoatNavigator,
        thread ref: GoatThreadRef,
        client: any GoatCoreClientProtocol
    ) -> (() -> Void)? {
        guard client is any GoatSecondarySettingsClientProtocol else { return nil }
        let clientThreadID = resolvedClientThreadID(ref: ref, client: client)
        let route = GoatRoute.settingsPage(
            .settingsEnvironmentAgentBehavior,
            GoatRouteParams([
                "environmentId": ref.environmentId,
                "threadId": clientThreadID,
                "section": "computerUse",
            ])
        )
        guard navigator.registry.canDraw(route) else { return nil }
        return {
            navigator.navigate(route)
        }
    }

    /// Routes "Ask a bot to follow…" (`followThread`) and "Stop following" (`stopFollowing`) through
    /// `GoatBotClientCalls` whenever the client exposes bot calls and the `.goatBot` route is registered.
    @MainActor
    static func routedBotFollowActions(
        through navigator: GoatNavigator,
        thread ref: GoatThreadRef,
        client: any GoatCoreClientProtocol,
        onAlert: (@MainActor (ThreadChromeAlert) -> Void)? = nil
    ) -> (followThread: (() -> Void)?, stopFollowing: (() -> Void)?) {
        guard let botClient = client as? any GoatBotClientCalls,
              navigator.registry.canDraw(.goatBot())
        else { return (nil, nil) }

        let rawThreadID = HostScopedThreadID.rawThreadID(from: ref.threadId)
        guard !rawThreadID.isEmpty else { return (nil, nil) }

        func reportError(title: String, message: String) {
            if let onAlert {
                onAlert(ThreadChromeAlert(title: title, message: message))
            } else {
                ThreadGitActionFeedbackStore.shared.recordFailure(title: title, description: message, for: ref)
            }
        }

        func dispatchFollow(stop: Bool) {
            let gateKey = "\(stop ? "stop" : "follow"):\(ref.environmentId):\(rawThreadID)"
            guard ThreadSideChatInFlightGate.followingThreadIDs.insert(gateKey).inserted else { return }
            Task { @MainActor in
                defer { ThreadSideChatInFlightGate.followingThreadIDs.remove(gateKey) }
                do {
                    let bots = try await botClient.goatBotList()
                    let candidates = bots.filter { $0.isConnected && !$0.chats.isEmpty }
                    // Never fall back to a bot on another computer (RN `cross_environment_follow` guardrail).
                    let targetEnv = ref.environmentId.trimmingCharacters(in: .whitespacesAndNewlines)
                    let matchingEnvCandidates = targetEnv.isEmpty
                        ? candidates
                        : candidates.filter { $0.machineID == targetEnv }
                    let preferred = matchingEnvCandidates.first(where: \.isMain)
                        ?? matchingEnvCandidates.first
                    guard let bot = preferred, let chat = bot.chats.first else {
                        reportError(
                            title: stop ? GoatL10n.sourceText("Could not stop following") : GoatL10n.sourceText("No bot available"),
                            message: GoatL10n.sourceText("No connected bot is available on this computer.")
                        )
                        return
                    }
                    let link = "[Thread](goat-thread://v1/\(rawThreadID))"
                    let text = stop
                        ? "Stop following this thread: \(link)"
                        : "Please follow this thread and update me on important changes: \(link)"
                    try await botClient.goatBotSend(
                        botID: bot.id,
                        chatID: chat.id,
                        text: text,
                        attachments: [],
                        clientKey: "thread-follow-\(UUID().uuidString.lowercased())"
                    )
                    ThreadGitActionFeedbackStore.shared.recordSuccess(
                        title: stop ? GoatL10n.sourceText("Asked \(bot.name) to stop following") : GoatL10n.sourceText("Asked \(bot.name) to follow"),
                        description: nil,
                        for: ref
                    )
                } catch is CancellationError {
                    return
                } catch {
                    reportError(
                        title: stop ? GoatL10n.sourceText("Could not stop following") : GoatL10n.sourceText("Could not follow thread"),
                        message: error.localizedDescription
                    )
                }
            }
        }

        return (
            followThread: { dispatchFollow(stop: false) },
            stopFollowing: { dispatchFollow(stop: true) }
        )
    }

    static func resolvedClientThreadID(
        ref: GoatThreadRef,
        client: any GoatCoreClientProtocol
    ) -> String {
        if HostScopedThreadID.parse(ref.threadId) != nil || ref.environmentId.isEmpty || isPreviewClient(client) {
            return ref.threadId
        }
        return HostScopedThreadID.format(environmentID: ref.environmentId, threadID: ref.threadId)
    }

    private static func isPreviewClient(_ client: any GoatCoreClientProtocol) -> Bool {
        if client is PreviewGoatCoreClient { return true }
        if let gated = client as? CutoverGatedGoatCoreClient {
            return isPreviewClient(gated.underlying)
        }
        if let forwarding = client as? any GoatCoreClientForwarding,
           let inner = forwarding.readyForwardingTarget
        {
            return isPreviewClient(inner)
        }
        return false
    }

    @MainActor
    private static func isViewingThread(_ ref: GoatThreadRef, in navigator: GoatNavigator) -> Bool {
        guard case .thread(.existing(let top)) = navigator.path.last else { return false }
        let topRaw = HostScopedThreadID.rawThreadID(from: top.threadId)
        let refRaw = HostScopedThreadID.rawThreadID(from: ref.threadId)
        guard topRaw == refRaw else { return false }
        return top.environmentId.isEmpty || ref.environmentId.isEmpty || top.environmentId == ref.environmentId
    }

    @MainActor
    private static func canCompleteNavigation(
        for ref: GoatThreadRef,
        startedOnStack: Bool,
        in navigator: GoatNavigator
    ) -> Bool {
        startedOnStack ? isViewingThread(ref, in: navigator) : navigator.path.isEmpty
    }

    @MainActor
    private static func resolvedLinkedThreadRef(
        targetThreadID: String,
        currentRef: GoatThreadRef,
        navigator: GoatNavigator
    ) -> GoatThreadRef {
        let targetEnv = HostScopedThreadID.environmentID(from: targetThreadID) ?? currentRef.environmentId
        let targetRaw = HostScopedThreadID.rawThreadID(from: targetThreadID)
        if navigator.path.count >= 2,
           case .thread(.existing(let below)) = navigator.path[navigator.path.count - 2],
           HostScopedThreadID.rawThreadID(from: below.threadId) == targetRaw,
           below.environmentId.isEmpty || targetEnv.isEmpty || below.environmentId == targetEnv
        {
            return below
        }
        let formattedID: String
        if HostScopedThreadID.parse(targetThreadID) != nil {
            formattedID = targetThreadID
        } else if HostScopedThreadID.parse(currentRef.threadId) != nil && !targetEnv.isEmpty {
            formattedID = HostScopedThreadID.format(environmentID: targetEnv, threadID: targetRaw)
        } else {
            formattedID = targetRaw
        }
        return GoatThreadRef(environmentId: targetEnv, threadId: formattedID)
    }

    /// A thread sheet opened on the machine the thread resolved to: the route that opened the thread may name none
    /// (RN passes the thread's own `environmentId`, `ThreadDetailScreen.tsx:1651-1657`).
    @MainActor
    private static func onResolvedMachine(
        _ ref: GoatThreadRef, navigator: GoatNavigator, route: @escaping (GoatThreadRef) -> GoatRoute
    ) -> ((String) -> Void)? {
        guard navigator.registry.canDraw(route(ref)) else { return nil }
        return { environmentID in
            navigator.navigate(route(onMachine(ref, environmentID)))
        }
    }

    /// The thread on the machine it resolved to; an empty resolution keeps the route's own machine.
    private static func onMachine(_ ref: GoatThreadRef, _ environmentID: String) -> GoatThreadRef {
        GoatThreadRef(environmentId: environmentID.isEmpty ? ref.environmentId : environmentID, threadId: ref.threadId)
    }
}
