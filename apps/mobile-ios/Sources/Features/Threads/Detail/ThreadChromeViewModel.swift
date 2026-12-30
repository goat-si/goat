import Foundation
import Observation

/// Thread chrome state: the host's header snapshot plus the Find bar and Board sheet, which the thread screen
/// presents itself (11C views). Every other control goes to `ThreadChromeDestinations`.
@Observable
@MainActor
public final class ThreadChromeViewModel {
    public let threadID: String
    private let client: any GoatCoreClientProtocol
    private let boardService: (any ThreadBoardServiceProtocol)?

    /// RN's loading state until the host answers; kept when the load fails, as RN keeps a null git status.
    public private(set) var snapshot: ThreadChromeSnapshot
    public private(set) var lastLoadError: String?
    /// What the last look at the host said the header controls can use.
    private(set) var readiness = ThreadChromeReadiness()
    /// Main thread ID when viewing a side chat (from `ThreadDetailSnapshot.summary.sideChatOfThreadID`).
    public private(set) var sideChatParentThreadID: String?
    /// Reconciled side-chat state from `ThreadDetailViewModel.loadState` so live `loadThreadChrome`
    /// never overwrites `canOpen: true` or parent-thread metadata.
    private var syncedDetailSideChat: (role: ThreadSideChatRole, parentThreadID: String?)?
    /// Non-nil while the Find bar is open.
    public private(set) var findViewModel: ConversationFindViewModel?
    /// Non-nil while the Board sheet is up.
    public var boardViewModel: ThreadBoardViewModel?
    /// Non-nil while the Computer use history sheet is up.
    var computerUseHistory: ThreadComputerUseHistoryModel?
    private var isReadingMenus = false
    private var needsMenuRead = false
    /// An alert RN shows from the Git quick action.
    public var alert: ThreadChromeAlert?
    /// The terminals waiting for the user's confirmation before they close (RN `confirmTerminalClose`).
    public private(set) var pendingTerminalClose: ThreadTerminalCloseRequest?

    public init(
        threadID: String,
        client: any GoatCoreClientProtocol,
        boardService: (any ThreadBoardServiceProtocol)? = nil
    ) {
        self.threadID = threadID
        self.client = client
        self.boardService = boardService
        self.snapshot = .unloaded(threadID: threadID)
    }

    private var isRemoteMachineThread: Bool {
        ThreadFloatingControlLogic.isRemoteMachineThread(threadID)
            || ThreadFloatingControlLogic.isRemoteMachineThread(HostScopedThreadID.rawThreadID(from: threadID))
    }

    /// Reconciles live side-chat eligibility and parent-thread identity from `ThreadDetailViewModel.loadState`.
    public func sync(loadState: ThreadDetailLoadState) {
        guard case .loaded(let detail) = loadState else { return }
        let trimmedParent = detail.summary.sideChatOfThreadID?.trimmingCharacters(in: .whitespacesAndNewlines)
        if let parentID = trimmedParent, !parentID.isEmpty {
            let existingCanArchive: Bool = if case .sideChat(_, let canArchive, _) = snapshot.sideChat { canArchive } else { true }
            let canArchive = existingCanArchive && !detail.isMachineOffline && !isRemoteMachineThread
            let existingSubtitle: String? = if case .sideChat(_, _, let subtitle) = snapshot.sideChat { subtitle } else { nil }
            syncedDetailSideChat = (.sideChat(hasParent: true, canArchive: canArchive, subtitle: existingSubtitle), parentID)
        } else {
            let canOpen = detail.sideChatAllowed && !detail.isMachineOffline
            syncedDetailSideChat = (.mainThread(canOpen: canOpen), nil)
        }
        applySyncedDetailSideChat()
    }

    /// Looks again at what the header controls depend on.
    func syncReadiness() {
        guard let live = ThreadDetailViewModel.readyLiveClient(client) else { return }
        var next = live.threadChromeReadiness(threadID: threadID)
        next.retry = readiness.retry + (lastLoadError == nil ? 0 : 1)
        if readiness != next { readiness = next }
    }

    public func load() async {
        do {
            var loaded = try await client.loadThreadChrome(threadID: threadID)
            if isRemoteMachineThread {
                loaded.isRemoteMachineThread = true
            }
            // The Board entry comes from its own request, so a reload keeps it until that answers.
            if loaded.board == nil { loaded.board = snapshot.board }
            snapshot = loaded
            applySyncedDetailSideChat()
            lastLoadError = nil
            // A thread on another computer asks that computer, as the Board itself does (RN `useMobileBoard.ts:57-60`).
            if !snapshot.isDraft, let boardService {
                if let boardEntry = await probeBoardEntry(boardService: boardService), !Task.isCancelled {
                    snapshot.board = boardEntry
                }
            }
            await refreshTerminals()
        } catch {
            lastLoadError = error.localizedDescription
        }
    }

    /// Asks the host which terminals the thread has. A refusal keeps what the phone already knows.
    private func refreshTerminals() async {
        guard !snapshot.isDraft, snapshot.canOpenTerminal, let live = try? await mobileLiveClient(client),
              (try? await live.loadTerminalSnapshot(threadID: threadID)) != nil else { return }
        await refreshMenus()
    }

    /// Takes the project scripts and terminals the host last sent. Runs on every workspace change, so it reads off the main
    /// actor, asks the host nothing, and folds changes that arrive meanwhile into one more read.
    func refreshMenus() async {
        guard !snapshot.isDraft, snapshot.canOpenTerminal, let live = ThreadDetailViewModel.readyLiveClient(client) else { return }
        if isReadingMenus {
            needsMenuRead = true
            return
        }
        isReadingMenus = true
        defer { isReadingMenus = false }
        repeat {
            needsMenuRead = false
            guard let menus = await Self.menus(of: threadID, projectID: snapshot.projectId, client: live) else { return }
            if snapshot.projectScripts != menus.projectScripts { snapshot.projectScripts = menus.projectScripts }
            if snapshot.terminalSessions != menus.terminalSessions { snapshot.terminalSessions = menus.terminalSessions }
        } while needsMenuRead
    }

    private nonisolated static func menus(
        of threadID: String, projectID: String?, client: LiveGoatCoreClient
    ) async -> ThreadChromeMenus? {
        client.threadChromeMenus(threadID: threadID, knownProjectID: projectID)
    }

    /// Side-effect-free board availability probe: on live hosts sends a read-only `board_action`
    /// `list_for_thread` RPC (never `subscribe_board`, never leaking Rust projector scopes or
    /// polluting `boardEvents`); on non-live preview/mock services falls back to `fetchBoard`.
    private func probeBoardEntry(
        boardService: any ThreadBoardServiceProtocol
    ) async -> ThreadBoardEntrySummary? {
        if let live = try? await mobileLiveClient(client) {
            guard let route = try? live.resolveDevSurfaceThreadRoute(scopedOrRawThreadID: threadID) else { return nil }
            let envID = route.transportEnvID
            var payload: [String: Any] = ["action": ["action": "list_for_thread", "threadId": route.rawThreadID]]
            if let machine = route.remoteMachine { payload["machine"] = machine.wireObject }
            let params = LiveGoatCoreClientProjections.encodeJSON(payload)
            let raw = (try? await live.performCanonicalRPC(
                environmentID: envID,
                method: "board_action",
                paramsJSON: params,
                clientRequestID: UUID().uuidString
            )) ?? nil
            guard let raw else { return nil }
            return Self.parseListedBoardSummary(from: raw) { boardID in
                live.frames.botSettings.boardEvents.cachedSnapshot(environmentID: envID, boardID: boardID)
            }
        }
        // Only the live client can ask the other computer; any other service would answer for this one.
        guard !snapshot.isRemoteMachineThread, let board = try? await boardService.fetchBoard(threadID: threadID) else {
            return nil
        }
        let needsYou = board.posts.filter { $0.needsAttention && !$0.isStaleAttention }.count
        let active = board.members.filter(\.isActive).count
        return ThreadBoardEntrySummary(boardID: board.boardID, needsYou: needsYou, active: active)
    }

    /// Parses the first non-tombstoned board from a `board_action` `list_for_thread` response.
    static func parseListedBoardSummary(
        from rawJSON: String,
        cachedSnapshot: (String) -> ThreadBoardSnapshot? = { _ in nil }
    ) -> ThreadBoardEntrySummary? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return nil }
        let actionObj = (root["boardAction"] as? [String: Any]) ?? root
        let resultObj = (actionObj["result"] as? [String: Any]) ?? actionObj
        guard let boards = resultObj["boards"] as? [[String: Any]] else { return nil }
        for item in boards {
            guard let summary = item["summary"] as? [String: Any],
                  let boardID = (summary["boardId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !boardID.isEmpty,
                  (summary["tombstoned"] as? Bool) != true
            else {
                continue
            }
            let cached = cachedSnapshot(boardID)
            let needsYou = cached?.posts.filter { $0.needsAttention && !$0.isStaleAttention }.count ?? 0
            let activeFromSummary = LiveGoatCoreClientProjections.uint64Value(summary["activeMemberCount"]).map(Int.init)
            let active = activeFromSummary ?? cached?.members.filter(\.isActive).count ?? 0
            return ThreadBoardEntrySummary(boardID: boardID, needsYou: needsYou, active: active)
        }
        return nil
    }

    private func applySyncedDetailSideChat() {
        guard let synced = syncedDetailSideChat else { return }
        sideChatParentThreadID = synced.parentThreadID
        if case .sideChat(let hasParent, let canArchive, let syncedSubtitle) = synced.role,
           case .sideChat(_, _, let currentSubtitle) = snapshot.sideChat
        {
            snapshot.sideChat = .sideChat(
                hasParent: hasParent,
                canArchive: canArchive,
                subtitle: currentSubtitle ?? syncedSubtitle
            )
        } else {
            snapshot.sideChat = synced.role
        }
    }

    /// Destinations wired by the shell plus the ones this screen runs itself: Copy thread (local clipboard), Find,
    /// Board, and closing terminals, which RN runs on the host from the thread screen (`useCloseThreadTerminals.ts`).
    public func available(with destinations: ThreadChromeDestinations) -> Set<ThreadChromeActionKind> {
        var kinds = destinations.available
        // The quick action's RN alerts (choose a feature branch, no open PR) run here.
        kinds.insert(.gitQuickAction)
        kinds.insert(.copyThread)
        kinds.insert(.findInThread)
        kinds.insert(.closeTerminals)
        kinds.insert(.openComputerUseHistory)
        if client is any GoatThreadOpsControlClientProtocol {
            kinds.insert(.revertCheckpoint)
        }
        if boardService != nil { kinds.insert(.openBoard) }
        return kinds
    }

    /// Canonical thread reference markdown chip (`[title](goat-context://v1/thread/<contextId>)`),
    /// matching RN `copyThreadShell` (`ThreadHeader.tsx:66-70`) and `toKindScopedComposerContextId`
    /// (`packages/shared/src/composerContextReferences.ts:43-74`), including remote thread IDs (`goat2-remote:...`).
    public static func threadReference(threadID: String, title: String) -> String {
        let collapsed = title
            .replacingOccurrences(of: #"[\[\]\\\r\n]"#, with: " ", options: .regularExpression)
            .replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
            .trimmingCharacters(in: .whitespaces)
        let label = String(collapsed.prefix(200))
        let contextID = sanitizedThreadContextID("thread_\(threadID)")
        return "[\(label.isEmpty ? "thread" : label)](goat-context://v1/thread/\(contextID))"
    }

    /// Mirrors `toComposerContextId` (`packages/shared/src/composerContextReferences.ts:59-67`):
    /// preserves valid `[A-Za-z0-9_-]{1,128}` IDs; otherwise slugs up to 48 chars + FNV-1a 64-bit hex digest.
    private static func sanitizedThreadContextID(_ raw: String) -> String {
        let validPattern = #"^[A-Za-z0-9_-]{1,128}$"#
        if raw.range(of: validPattern, options: .regularExpression) != nil {
            return raw
        }
        let slugRaw = raw
            .replacingOccurrences(of: #"[^A-Za-z0-9_-]+"#, with: "-", options: .regularExpression)
            .trimmingCharacters(in: CharacterSet(charactersIn: "-"))
        let slug = String(slugRaw.prefix(48))
        let digest = fnv1a64PairHex(raw)
        return "\(slug.isEmpty ? "ctx" : slug)-\(digest)"
    }

    /// Exact port of `fnv1a64` in `packages/shared/src/composerContextReferences.ts:48-57` (UTF-16 code units).
    private static func fnv1a64PairHex(_ value: String) -> String {
        let units = Array(value.utf16)
        var forward: UInt32 = 0x811c9dc5
        var reverse: UInt32 = 0x9dc5811c
        for index in units.indices {
            forward ^= UInt32(units[index])
            forward = forward &* 0x01000193
            reverse ^= UInt32(units[units.count - 1 - index])
            reverse = reverse &* 0x01000193
        }
        return String(format: "%08x%08x", forward, reverse)
    }

    /// Runs a menu or bar action. `messages` feeds Find; `threadTitle` feeds Copy thread when no external handler overrides it.
    public func perform(
        _ action: ThreadChromeAction,
        destinations: ThreadChromeDestinations,
        messages: [ThreadMessageItem],
        threadTitle: String = ""
    ) {
        switch action {
        case .copyThread:
            if !destinations.perform(.copyThread) {
                ThreadFeedClipboard.copy(Self.threadReference(threadID: threadID, title: threadTitle))
                GoatHaptics.shared.trigger(.selectionTick)
            }
        case .findInThread:
            openFind(messages: messages)
        case .openBoard:
            guard let boardService, snapshot.board != nil else { return }
            boardViewModel = ThreadBoardViewModel(threadID: threadID, service: boardService)
        case .openComputerUseHistory:
            computerUseHistory = ThreadComputerUseHistoryModel(threadID: threadID, client: client)
        case .gitQuickAction:
            alert = destinations.perform(
                ThreadGitMenuLogic.quickIntent(for: snapshot),
                terms: snapshot.gitStatus?.terminology ?? .pullRequest
            )
        case .closeTerminals(let ids):
            let sessions = snapshot.terminalSessions.filter { ids.contains($0.id) }
            guard !sessions.isEmpty else { return }
            pendingTerminalClose = ThreadTerminalCloseRequest(sessions: sessions)
        default:
            destinations.perform(action)
        }
    }

    public func cancelTerminalClose() {
        pendingTerminalClose = nil
    }

    /// Closes the confirmed terminals one by one, then reloads the header. RN re-checks terminal operate access
    /// first and shows one alert when any close failed (`terminalClose.ts:38-58`).
    public func confirmTerminalClose(_ confirmed: ThreadTerminalCloseRequest? = nil) async {
        guard let request = confirmed ?? pendingTerminalClose else { return }
        pendingTerminalClose = nil
        guard snapshot.canOperateTerminal else { return }
        var closedAll = true
        for session in request.sessions {
            do { _ = try await client.closeTerminalSession(sessionID: session.id) } catch { closedAll = false }
        }
        if !closedAll {
            alert = ThreadChromeAlert(title: GoatL10n.sourceText("Couldn't close terminal"), message: GoatL10n.sourceText("Check the connection and try again."))
        }
        await load()
    }

    /// Opens Find, or focuses the open bar again (RN `ConversationFindBar.tsx:120-123`).
    public func openFind(messages: [ThreadMessageItem]) {
        if let findViewModel {
            findViewModel.open()
            return
        }
        findViewModel = ConversationFindViewModel(messages: messages)
    }

    public func closeFind() {
        findViewModel = nil
    }

    /// Keeps Find's entries in step with the conversation while the bar is open.
    public func updateFindEntries(_ messages: [ThreadMessageItem]) {
        findViewModel?.updateEntries(messages.filter { !$0.body.isEmpty }.map(ConversationFindEntry.init(message:)))
    }

    public func closeBoard() {
        boardViewModel = nil
    }
}

/// Terminals picked in the header's Close terminal submenu, with RN's one confirmation naming each of them
/// (`terminalClose.ts:9-22`).
public struct ThreadTerminalCloseRequest: Sendable, Equatable {
    public let sessions: [ThreadTerminalSessionSummary]
    public var title: String { terminalCloseCopy(labels: sessions.map(\.displayLabel)).title }
    public var message: String { terminalCloseCopy(labels: sessions.map(\.displayLabel)).message }
}
