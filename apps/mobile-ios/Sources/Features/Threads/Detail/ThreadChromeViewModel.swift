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
    /// Non-nil while the Find bar is open.
    public private(set) var findViewModel: ConversationFindViewModel?
    /// Non-nil while the Board sheet is up.
    public var boardViewModel: ThreadBoardViewModel?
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

    public func load() async {
        do {
            snapshot = try await client.loadThreadChrome(threadID: threadID)
            lastLoadError = nil
        } catch {
            lastLoadError = error.localizedDescription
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
            alert = ThreadChromeAlert(title: "Couldn't close terminal", message: "Check the connection and try again.")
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
