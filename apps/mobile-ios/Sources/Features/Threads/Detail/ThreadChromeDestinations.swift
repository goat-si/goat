import Foundation

/// Where the thread chrome's controls lead. The thread screen presents nothing from other features itself:
/// the shell's navigator fills these in. A nil closure leaves its control out, so nothing is ever a dead button.
@MainActor
public struct ThreadChromeDestinations {
    /// Push `ThreadReview` (RN `Stack.tsx:925-928`).
    public var openReview: (() -> Void)?
    /// Form sheet `GitOverview`, detent 0.55 with grabber (RN `Stack.tsx:1012-1020`).
    public var openGitOverview: (() -> Void)?
    /// Push `ThreadFiles` (RN `Stack.tsx:950-956`); the iPad split view opens the files inspector.
    public var openFiles: (() -> Void)?
    /// Push `ThreadTerminal`, optionally on one terminal (RN `Stack.tsx:893-896`).
    public var openTerminal: ((String?) -> Void)?
    /// Opens a new terminal; gets the ids the thread already lists.
    public var openNewTerminal: (([String]) -> Void)?
    /// Runs a project script and opens its terminal (RN `ThreadRouteScreen.tsx:930-950`).
    public var runProjectScript: ((String) -> Void)?
    /// Opens the branch's open change request (RN `useOpenPullRequest`); false when it could not be opened.
    public var openChangeRequest: ((String) -> Bool)?
    /// The thread ref the routed Git actions record their feedback under (set by the navigator wiring).
    public var gitActionsThread: GoatThreadRef?
    public var pullBranch: (() -> Void)?
    public var runGitAction: ((ThreadGitStackedAction) -> Void)?
    /// Default-branch confirmation (RN `GitConfirm` route).
    public var confirmGitAction: ((ThreadGitStackedAction) -> Void)?
    public var mergeBack: (() -> Void)?
    /// Copies the thread chip (RN `copyThreadShell`, composer-context clipboard).
    public var copyThread: (() -> Void)?
    public var openSideChat: (() -> Void)?
    /// Starts another side chat. Set only while the thread shows one already.
    public var newSideChat: (() -> Void)?
    public var backToMainThread: (() -> Void)?
    public var archiveSideChat: (() -> Void)?
    public var deleteSideChat: (() -> Void)?
    public var openComputerUseHistory: (() -> Void)?
    public var followThread: (() -> Void)?
    public var stopFollowing: (() -> Void)?
    /// Split view's New task (RN `startNewTask`, `useThreadHeaderOptions.tsx:91-98`).
    public var startNewTask: (() -> Void)?
    /// Find's Search history: opens `HistorySearchSheet` with the query (RN `ConversationFind.tsx:69-80`).
    public var openHistorySearch: ((String) -> Void)?
    /// Opens the branch's pull request in the thread's project (RN `useOpenPullRequest` with `thread.projectId`);
    /// `resolved(projectId:)` turns it into `openChangeRequest` once the chrome snapshot names the project.
    public var openChangeRequestInProject: ((_ url: String, _ projectId: String) -> Bool)?
    /// View PR as RN's `useOpenPullRequest` does: the in-app PullRequest screen when the thread names its project and
    /// the screen can draw the URL, else the URL outside the app (`useOpenPullRequest.ts:31-36`). False only for a URL
    /// that may not be opened, which shows "Unable to open" (`ThreadGitControls.tsx:248-252`).
    public var openChangeRequestWithFallback: ((_ url: String, _ projectId: String?, _ openExternalURL: @escaping (URL) -> Void) -> Bool)?
    /// Opens another thread on this thread's machine, e.g. the side chat a /side or /btw command started
    /// (RN `useSideChatCommand.ts` opens `{ environmentId: thread.environmentId, threadId }` with `useOpenLinkedThread`).
    public var openThread: ((_ threadId: String, _ environmentID: String) -> Void)?
    /// The floating working control's segments (device, browser, agents, queue).
    public var floating = ThreadFloatingControlDestinations()

    public init(
        openReview: (() -> Void)? = nil,
        openGitOverview: (() -> Void)? = nil,
        openFiles: (() -> Void)? = nil,
        openTerminal: ((String?) -> Void)? = nil,
        openNewTerminal: (([String]) -> Void)? = nil,
        runProjectScript: ((String) -> Void)? = nil,
        openChangeRequest: ((String) -> Bool)? = nil,
        pullBranch: (() -> Void)? = nil,
        runGitAction: ((ThreadGitStackedAction) -> Void)? = nil,
        confirmGitAction: ((ThreadGitStackedAction) -> Void)? = nil,
        mergeBack: (() -> Void)? = nil,
        copyThread: (() -> Void)? = nil,
        openSideChat: (() -> Void)? = nil,
        backToMainThread: (() -> Void)? = nil,
        archiveSideChat: (() -> Void)? = nil,
        deleteSideChat: (() -> Void)? = nil,
        openComputerUseHistory: (() -> Void)? = nil,
        followThread: (() -> Void)? = nil,
        stopFollowing: (() -> Void)? = nil,
        startNewTask: (() -> Void)? = nil,
        openHistorySearch: ((String) -> Void)? = nil,
        openChangeRequestInProject: ((_ url: String, _ projectId: String) -> Bool)? = nil,
        openThread: ((_ threadId: String, _ environmentID: String) -> Void)? = nil
    ) {
        self.openReview = openReview
        self.openGitOverview = openGitOverview
        self.openFiles = openFiles
        self.openTerminal = openTerminal
        self.openNewTerminal = openNewTerminal
        self.runProjectScript = runProjectScript
        self.openChangeRequest = openChangeRequest
        self.pullBranch = pullBranch
        self.runGitAction = runGitAction
        self.confirmGitAction = confirmGitAction
        self.mergeBack = mergeBack
        self.copyThread = copyThread
        self.openSideChat = openSideChat
        self.backToMainThread = backToMainThread
        self.archiveSideChat = archiveSideChat
        self.deleteSideChat = deleteSideChat
        self.openComputerUseHistory = openComputerUseHistory
        self.followThread = followThread
        self.stopFollowing = stopFollowing
        self.startNewTask = startNewTask
        self.openHistorySearch = openHistorySearch
        self.openChangeRequestInProject = openChangeRequestInProject
        self.openThread = openThread
    }

    /// No destination wired yet.
    public static var none: ThreadChromeDestinations { ThreadChromeDestinations() }

    /// The thread the Git action feedback is read under (P13G-03). The header's Git actions and the Git screens it
    /// opens record under the route's thread ref, whose machine can be empty when the thread was opened before the
    /// snapshot named it; the toast reads the same key. Without routed Git actions it is the resolved machine.
    public func gitFeedbackThread(resolvedMachineID: String?, threadID: String) -> GoatThreadRef {
        gitActionsThread ?? GoatThreadRef(environmentId: resolvedMachineID ?? "", threadId: threadID)
    }

    /// These destinations for a thread in `projectId`: View PR opens in the app only when the thread names its
    /// project, as RN's `useOpenPullRequest` needs `thread.projectId`. An explicit `openChangeRequest` wins.
    /// `openExternalURL` is the screen's system URL opener; with it View PR falls back to the browser (P17B-08).
    public func resolved(projectId: String?, openExternalURL: ((URL) -> Void)? = nil) -> ThreadChromeDestinations {
        var copy = self
        let trimmed = projectId?.trimmingCharacters(in: .whitespacesAndNewlines)
        if copy.openChangeRequest == nil, let open = openChangeRequestWithFallback, let openExternalURL {
            let project = trimmed.flatMap { $0.isEmpty ? nil : $0 }
            copy.openChangeRequest = { url in open(url, project, openExternalURL) }
        } else if copy.openChangeRequest == nil, let open = openChangeRequestInProject, let trimmed, !trimmed.isEmpty {
            copy.openChangeRequest = { url in open(url, trimmed) }
        }
        return copy
    }

    /// The destinations that are wired.
    public var available: Set<ThreadChromeActionKind> {
        let wired: [(ThreadChromeActionKind, Bool)] = [
            (.openReview, openReview != nil),
            (.openGitOverview, openGitOverview != nil),
            (.openFiles, openFiles != nil),
            (.openTerminal, openTerminal != nil),
            (.openNewTerminal, openNewTerminal != nil),
            (.runProjectScript, runProjectScript != nil),
            (.openChangeRequest, openChangeRequest != nil),
            (.pullBranch, pullBranch != nil),
            (.runGitAction, runGitAction != nil),
            (.confirmGitAction, confirmGitAction != nil),
            (.mergeBack, mergeBack != nil),
            (.copyThread, copyThread != nil),
            (.openBrowser, floating.openBrowserPreview != nil),
            (.openSideChat, openSideChat != nil),
            (.newSideChat, newSideChat != nil),
            (.backToMainThread, backToMainThread != nil),
            (.openParentThread, openThread != nil),
            (.archiveSideChat, archiveSideChat != nil),
            (.deleteSideChat, deleteSideChat != nil),
            (.openComputerUseHistory, openComputerUseHistory != nil),
            (.followThread, followThread != nil),
            (.stopFollowing, stopFollowing != nil),
            (.startNewTask, startNewTask != nil),
            (.openHistorySearch, openHistorySearch != nil),
        ]
        return Set(wired.filter(\.1).map(\.0))
    }

    /// Runs a navigation action. Returns false when the destination is not wired.
    @discardableResult
    public func perform(_ action: ThreadChromeAction) -> Bool {
        func run(_ closure: (() -> Void)?) -> Bool {
            guard let closure else { return false }
            closure()
            return true
        }
        switch action {
        case .openReview: return run(openReview)
        case .mergeBack: return run(mergeBack)
        case .openGitOverview: return run(openGitOverview)
        case .openFiles: return run(openFiles)
        case .openTerminal(let id): return run(openTerminal.map { open in { open(id) } })
        case .openNewTerminal(let listed): return run(openNewTerminal.map { open in { open(listed) } })
        case .runProjectScript(let id): return run(runProjectScript.map { start in { start(id) } })
        case .copyThread: return run(copyThread)
        case .openBrowser: return run(floating.openBrowserPreview.map { open in { open(gitActionsThread?.environmentId ?? "") } })
        case .openSideChat: return run(openSideChat)
        case .newSideChat: return run(newSideChat)
        case .backToMainThread: return run(backToMainThread)
        case .openParentThread(let parent): return run(openThread.map { open in { open(parent.threadID, parent.environmentID) } })
        case .archiveSideChat: return run(archiveSideChat)
        case .deleteSideChat: return run(deleteSideChat)
        case .openComputerUseHistory: return run(openComputerUseHistory)
        case .followThread: return run(followThread)
        case .stopFollowing: return run(stopFollowing)
        case .startNewTask: return run(startNewTask)
        // The thread screen runs these itself (ThreadChromeViewModel / ThreadDetailView).
        case .none, .gitQuickAction, .openBoard, .findInThread, .closeTerminals, .revertCheckpoint, .undoCheckpointRevert: return false
        }
    }

    /// Runs the Git quick action's intent. Returns the alert RN shows instead, if any; `.none` and unwired
    /// destinations do nothing.
    public func perform(
        _ intent: ThreadGitQuickIntent,
        terms: ChangeRequestTerminology = .pullRequest
    ) -> ThreadChromeAlert? {
        switch intent {
        case .none:
            return nil
        case .chooseFeatureBranch:
            return .chooseFeatureBranch
        case .noOpenChangeRequest(let terms):
            return .noOpenChangeRequest(terms)
        case .openChangeRequest(let url):
            guard let openChangeRequest else { return nil }
            return openChangeRequest(url) ? nil : .unableToOpenChangeRequest(terms)
        case .pull:
            pullBranch?()
        case .run(let action):
            runGitAction?(action)
        case .confirm(let action):
            confirmGitAction?(action)
        }
        return nil
    }
}
