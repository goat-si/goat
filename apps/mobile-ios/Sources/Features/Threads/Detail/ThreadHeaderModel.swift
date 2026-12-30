import Foundation

/// Everything a chrome control can ask for. The view model runs Find and Board itself and hands the rest to
/// `ThreadChromeDestinations`.
public enum ThreadChromeAction: Sendable, Equatable, Hashable {
    case none
    case gitQuickAction
    case openReview
    case mergeBack
    case openGitOverview
    case openFiles
    case openTerminal(terminalID: String?)
    /// RN allocates the next terminal id from the ones the thread lists (`ThreadRouteScreen.tsx:854-870`).
    case openNewTerminal(listed: [String])
    case closeTerminals([String])
    case runProjectScript(id: String)
    case openBoard
    case copyThread
    case findInThread
    case openSideChat
    case newSideChat
    case backToMainThread
    case openBrowser
    /// Opens the thread this one was forked from or started by.
    case openParentThread(ThreadParentLink)
    case archiveSideChat
    case deleteSideChat
    case openComputerUseHistory
    case followThread
    case stopFollowing
    case startNewTask
    case revertCheckpoint
    case undoCheckpointRevert

    public var kind: ThreadChromeActionKind {
        switch self {
        case .none, .gitQuickAction: return .gitQuickAction
        case .openReview: return .openReview
        case .mergeBack: return .mergeBack
        case .openGitOverview: return .openGitOverview
        case .openFiles: return .openFiles
        case .openTerminal: return .openTerminal
        case .openNewTerminal: return .openNewTerminal
        case .closeTerminals: return .closeTerminals
        case .runProjectScript: return .runProjectScript
        case .openBoard: return .openBoard
        case .copyThread: return .copyThread
        case .findInThread: return .findInThread
        case .openSideChat: return .openSideChat
        case .newSideChat: return .newSideChat
        case .openBrowser: return .openBrowser
        case .backToMainThread: return .backToMainThread
        case .openParentThread: return .openParentThread
        case .archiveSideChat: return .archiveSideChat
        case .deleteSideChat: return .deleteSideChat
        case .openComputerUseHistory: return .openComputerUseHistory
        case .followThread: return .followThread
        case .stopFollowing: return .stopFollowing
        case .startNewTask: return .startNewTask
        case .revertCheckpoint: return .revertCheckpoint
        case .undoCheckpointRevert: return .undoCheckpointRevert
        }
    }
}

/// A destination's identity, used to ask whether it is wired.
public enum ThreadChromeActionKind: Sendable, Equatable, Hashable, CaseIterable {
    case gitQuickAction, openChangeRequest, pullBranch, runGitAction, confirmGitAction
    case openReview, mergeBack, openGitOverview, openFiles
    case openTerminal, openNewTerminal, closeTerminals, runProjectScript
    case openBoard, copyThread, findInThread, openBrowser
    case openSideChat, newSideChat, backToMainThread, openParentThread, archiveSideChat, deleteSideChat
    case openComputerUseHistory, followThread, stopFollowing
    case startNewTask, openHistorySearch
    case revertCheckpoint, undoCheckpointRevert
}

/// One row of a header menu: a title, an optional quiet second line (iOS menu description), an optional SF Symbol.
public struct ThreadMenuEntry: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let title: String
    public let subtitle: String?
    public let symbol: String?
    public let disabled: Bool
    public let destructive: Bool
    /// A submenu (RN `type: "submenu"`); nil for a plain action.
    public let children: [ThreadMenuEntry]?
    public let action: ThreadChromeAction

    public init(
        id: String,
        title: String,
        subtitle: String? = nil,
        symbol: String? = nil,
        disabled: Bool = false,
        destructive: Bool = false,
        children: [ThreadMenuEntry]? = nil,
        action: ThreadChromeAction
    ) {
        self.id = id
        self.title = title
        self.subtitle = subtitle
        self.symbol = symbol
        self.disabled = disabled
        self.destructive = destructive
        self.children = children
        self.action = action
    }
}

/// How the device lays out the thread header (RN `layout.usesSplitView`, `usesOneTapTerminalButton`).
public struct ThreadHeaderLayout: Sendable, Equatable, Hashable {
    /// Split view orders Files, Git, Terminal (`ThreadGitControls.tsx:517-519`).
    public let usesSplitView: Bool
    /// Phones get a one-tap Terminal button; iPad keeps the Terminal menu (`ThreadGitControls.logic.ts:25-31`).
    public let oneTapTerminal: Bool

    public init(usesSplitView: Bool, oneTapTerminal: Bool) {
        self.usesSplitView = usesSplitView
        self.oneTapTerminal = oneTapTerminal
    }

    public static let phone = ThreadHeaderLayout(usesSplitView: false, oneTapTerminal: true)
    public static let padSplit = ThreadHeaderLayout(usesSplitView: true, oneTapTerminal: false)
}

/// A nav-bar item of the thread screen.
public enum ThreadHeaderItem: Sendable, Equatable, Hashable, Identifiable {
    case git
    case files(disabled: Bool)
    case terminalButton(liveCount: Int, disabled: Bool)
    case terminalMenu(disabled: Bool)
    case sideChatFinish
    case threadActions

    public var id: String {
        switch self {
        case .git: return "thread-right-git"
        case .files: return "thread-right-files"
        case .terminalButton, .terminalMenu: return "thread-right-terminal"
        case .sideChatFinish: return "side-chat-finish-archive"
        case .threadActions: return "thread-actions"
        }
    }
}

/// Pure rules for the thread header (RN `ThreadHeader.tsx`, `ThreadGitControls.tsx`, `useThreadHeaderOptions.tsx`).
public enum ThreadHeaderLogic {
    /// Actions the host refuses from a phone (LocalUiOnly in phone_policy.rs:792). Undo sends the same frame.
    public static let phoneRefusedActions: Set<ThreadChromeActionKind> = [.revertCheckpoint, .undoCheckpointRevert]

    /// The wired actions a phone may offer. The live header passes only these to the entry builders below.
    public static func phoneAllowed(_ kinds: Set<ThreadChromeActionKind>) -> Set<ThreadChromeActionKind> {
        kinds.subtracting(phoneRefusedActions)
    }

    /// The nav-bar items in RN `unstable_headerRightItems` array order (trailing-to-leading in UIKit
    /// `rightBarButtonItems`); `ThreadHeaderToolbar.visualTrailingItems(from:)` reverses this for
    /// SwiftUI's leading-to-trailing `ToolbarItemGroup` layout (`[ •••  >_  folder  branch ]` on phone).
    public static func items(
        snapshot: ThreadChromeSnapshot,
        layout: ThreadHeaderLayout,
        available: Set<ThreadChromeActionKind>
    ) -> [ThreadHeaderItem] {
        if case .sideChat(_, let canArchive, _) = snapshot.sideChat {
            // Trailing-to-leading order for `visualTrailingItems(from:)` reversal -> visually `[ ✓ 끝내기, ⋯ ]`.
            var sideItems: [ThreadHeaderItem] = []
            if !threadActionEntries(snapshot: snapshot, layout: layout, available: available).isEmpty {
                sideItems.append(.threadActions)
            }
            if canArchive && available.contains(.archiveSideChat) {
                sideItems.append(.sideChatFinish)
            }
            return sideItems
        }
        let git: ThreadHeaderItem? = snapshot.localWorkspaceAvailable && gitMenuIsActionable(snapshot: snapshot, available: available)
            ? .git
            : nil
        let files: ThreadHeaderItem? = available.contains(.openFiles) ? .files(disabled: !snapshot.canOpenFiles) : nil
        let terminal: ThreadHeaderItem?
        if !available.contains(.openTerminal) {
            terminal = nil
        } else if layout.oneTapTerminal {
            terminal = .terminalButton(liveCount: snapshot.terminalLiveCount, disabled: !snapshot.canOpenTerminal)
        } else {
            terminal = .terminalMenu(disabled: !snapshot.canOpenTerminal)
        }
        let ordered = layout.usesSplitView ? [files, git, terminal] : [git, files, terminal]
        var items = ordered.compactMap { $0 }
        if !threadActionEntries(snapshot: snapshot, layout: layout, available: available).isEmpty {
            items.append(.threadActions)
        }
        return items
    }

    /// P7T1b-05: Git stays in the bar only while one of its menu rows can run; a menu of disabled rows is hidden
    /// until its destinations register (the Git lane's `ThreadGitChromeBridge.hasActionableGitMenuEntry`).
    public static func gitMenuIsActionable(snapshot: ThreadChromeSnapshot, available: Set<ThreadChromeActionKind>) -> Bool {
        let quick = ThreadGitMenuLogic.quickAction(for: snapshot)
        return ThreadGitChromeBridge.hasActionableGitMenuEntry(
            isRepo: snapshot.gitStatus?.isRepo ?? true,
            hasThread: snapshot.hasThread,
            quickActionDisabled: quick.disabled,
            canOpenQuickAction: available.contains(ThreadGitMenuLogic.quickIntentKind(for: snapshot)),
            canOpenReview: available.contains(.openReview),
            canOpenGitOverview: available.contains(.openGitOverview),
            mergeBackAvailable: snapshot.mergeBackAvailable,
            canMergeBack: available.contains(.mergeBack)
        )
    }

    /// The composer's /board: RN passes `board?.open` (`ThreadComposer.tsx:373`), the same Board Thread actions
    /// lists (`ThreadHeader.tsx:56`), so a draft or a thread without a board has none.
    public static func composerOpensBoard(snapshot: ThreadChromeSnapshot, available: Set<ThreadChromeActionKind>) -> Bool {
        !snapshot.isDraft && snapshot.board != nil && available.contains(.openBoard)
    }

    /// The split view's leading item: New task, unless the thread is a draft (`useThreadHeaderOptions.tsx:89-98`).
    /// The system draws the sidebar toggle; the back chevron is hidden in split view (`:130`).
    public static func showsNewTask(
        snapshot: ThreadChromeSnapshot,
        layout: ThreadHeaderLayout,
        available: Set<ThreadChromeActionKind>
    ) -> Bool {
        layout.usesSplitView && !snapshot.isDraft && available.contains(.startNewTask)
    }

    /// Find's Search history, for threads on this machine (`ConversationFind.tsx:63-74`).
    public static func showsSearchHistory(snapshot: ThreadChromeSnapshot, available: Set<ThreadChromeActionKind>) -> Bool {
        !snapshot.isRemoteMachineThread && available.contains(.openHistorySearch)
    }

    /// RN `terminalButtonLabel` (`ThreadGitControls.logic.ts:44-48`).
    public static func terminalButtonLabel(liveCount: Int) -> String {
        liveCount > 0 ? GoatL10n.sourceText("Open terminal (\(liveCount) running)") : GoatL10n.sourceText("Open terminal")
    }

    /// RN glyph: `terminal.fill` while a terminal runs (`ThreadGitControls.tsx:358`).
    public static func terminalSymbol(liveCount: Int) -> String {
        liveCount > 0 ? "terminal.fill" : "terminal"
    }

    /// iPad's Terminal menu (RN `ThreadGitControls.tsx:366-431`).
    public static func terminalMenuEntries(
        snapshot: ThreadChromeSnapshot,
        available: Set<ThreadChromeActionKind>
    ) -> [ThreadMenuEntry] {
        var entries: [ThreadMenuEntry] = []
        if snapshot.projectScripts.isEmpty {
            entries.append(ThreadMenuEntry(
                id: "terminal-no-scripts",
                title: GoatL10n.sourceText("No project scripts"),
                subtitle: GoatL10n.sourceText("This project has no saved scripts yet"),
                symbol: "play",
                disabled: true,
                action: .none
            ))
        } else if available.contains(.runProjectScript) {
            entries += snapshot.projectScripts.map { script in
                ThreadMenuEntry(
                    id: "terminal-script-\(script.id)",
                    title: script.label,
                    subtitle: script.command,
                    symbol: script.symbolName,
                    disabled: !snapshot.canOperateTerminal,
                    action: .runProjectScript(id: script.id)
                )
            }
        }
        entries += snapshot.terminalSessions.map { session in
            ThreadMenuEntry(
                id: "terminal-session-\(session.id)",
                title: session.displayLabel,
                subtitle: session.subtitle,
                symbol: "terminal",
                action: .openTerminal(terminalID: session.id)
            )
        }
        if available.contains(.openNewTerminal) {
            entries.append(ThreadMenuEntry(
                id: "terminal-new",
                title: GoatL10n.sourceText("Open new terminal"),
                subtitle: GoatL10n.sourceText("Start another shell for this thread"),
                symbol: "plus",
                disabled: !snapshot.canOperateTerminal,
                action: .openNewTerminal(listed: snapshot.terminalSessions.map(\.id))
            ))
        }
        let sessions = snapshot.terminalSessions
        if available.contains(.closeTerminals) && snapshot.canOperateTerminal && !sessions.isEmpty {
            var children = sessions.map { session in
                ThreadMenuEntry(
                    id: "terminal-close-\(session.id)",
                    title: session.displayLabel,
                    subtitle: session.subtitle,
                    destructive: true,
                    action: .closeTerminals([session.id])
                )
            }
            if sessions.count > 1 {
                children.append(ThreadMenuEntry(
                    id: "terminal-close-all",
                    title: GoatL10n.sourceText("Close all terminals"),
                    subtitle: GoatL10n.sourceText("Stops \(sessions.count) shells"),
                    destructive: true,
                    action: .closeTerminals(sessions.map(\.id))
                ))
            }
            entries.append(ThreadMenuEntry(
                id: "terminal-close",
                title: GoatL10n.sourceText("Close terminal"),
                symbol: "xmark",
                children: children,
                action: .none
            ))
        }
        return entries
    }

    /// The ellipsis menu "Thread actions", in RN order (`ThreadHeader.tsx:55-103`).
    public static func threadActionEntries(
        snapshot: ThreadChromeSnapshot,
        layout: ThreadHeaderLayout,
        available: Set<ThreadChromeActionKind>,
        locale: Locale = Locale(identifier: "en")
    ) -> [ThreadMenuEntry] {
        var entries: [ThreadMenuEntry] = []
        func add(_ kind: ThreadChromeActionKind, _ entry: ThreadMenuEntry) {
            if available.contains(kind) { entries.append(entry) }
        }
        if !snapshot.isDraft, let board = snapshot.board {
            add(.openBoard, ThreadMenuEntry(
                id: "board", title: GoatL10n.sourceText("Board", ko: "보드", locale: locale),
                subtitle: boardMenuSubtitle(needsYou: board.needsYou, active: board.active, locale: locale),
                action: .openBoard
            ))
        }
        if !snapshot.isDraft {
            add(.copyThread, ThreadMenuEntry(
                id: "copy-thread", title: GoatL10n.sourceText("Copy thread", ko: "스레드 복사", locale: locale), action: .copyThread
            ))
            add(.findInThread, ThreadMenuEntry(
                id: "find-in-thread", title: GoatL10n.sourceText("Find in thread", ko: "스레드에서 찾기", locale: locale), action: .findInThread
            ))
            // Also without a tab: the browser screen offers to open the first page.
            add(.openBrowser, ThreadMenuEntry(
                id: "open-browser", title: ThreadDetailCopy.openBrowser(locale), symbol: "globe", action: .openBrowser
            ))
            add(.revertCheckpoint, ThreadMenuEntry(
                id: "revert-checkpoint",
                title: GoatL10n.sourceText("Revert to checkpoint…", ko: "체크포인트로 되돌리기…", locale: locale),
                symbol: "clock.arrow.circlepath",
                action: .revertCheckpoint
            ))
            add(.undoCheckpointRevert, ThreadMenuEntry(
                id: "undo-checkpoint-revert",
                title: GoatL10n.sourceText("Undo last revert", ko: "마지막 되돌리기 취소", locale: locale),
                symbol: "arrow.uturn.backward",
                action: .undoCheckpointRevert
            ))
        }
        if layout.oneTapTerminal && snapshot.canOperateTerminal {
            for script in snapshot.projectScripts {
                add(.runProjectScript, ThreadMenuEntry(
                    id: "project-script:\(script.id)",
                    title: GoatL10n.sourceText("Run \(script.label)", ko: "\(script.label) 실행", locale: locale),
                    action: .runProjectScript(id: script.id)
                ))
            }
        }
        if !snapshot.isDraft, let parent = snapshot.parentThread {
            add(.openParentThread, ThreadMenuEntry(
                id: "open-parent-thread",
                title: GoatL10n.sourceText("Open parent thread", ko: "상위 스레드 열기", locale: locale),
                subtitle: parent.title,
                symbol: "arrow.turn.left.up",
                action: .openParentThread(parent)
            ))
        }
        switch snapshot.sideChat {
        case .mainThread(let canOpen):
            if canOpen {
                add(.openSideChat, ThreadMenuEntry(
                    id: "side-chat-open", title: GoatL10n.sourceText("Open side chat", ko: "사이드 채팅 열기", locale: locale), action: .openSideChat
                ))
                add(.newSideChat, ThreadMenuEntry(
                    id: "side-chat-new",
                    title: GoatL10n.sourceText("New side chat", ko: "새 사이드 채팅", locale: locale),
                    action: .newSideChat
                ))
            }
        case .sideChat(let hasParent, let canArchive, _):
            if hasParent {
                add(.backToMainThread, ThreadMenuEntry(
                    id: "side-chat-back",
                    title: GoatL10n.sourceText("Back to main thread", ko: "메인 스레드로 돌아가기", locale: locale),
                    action: .backToMainThread
                ))
            }
            if canArchive {
                add(.archiveSideChat, ThreadMenuEntry(
                    id: "side-chat-archive",
                    title: GoatL10n.sourceText("Archive side chat", ko: "사이드 채팅 보관", locale: locale),
                    symbol: "checkmark.circle",
                    action: .archiveSideChat
                ))
                add(.deleteSideChat, ThreadMenuEntry(
                    id: "side-chat-delete",
                    title: GoatL10n.sourceText("Delete side chat", ko: "사이드 채팅 삭제", locale: locale),
                    symbol: "trash",
                    destructive: true,
                    action: .deleteSideChat
                ))
            }
        }
        if !snapshot.isDraft && snapshot.remoteManagementReason == nil {
            if snapshot.canReadComputerUseHistory {
                add(.openComputerUseHistory, ThreadMenuEntry(
                    id: "input-history",
                    title: GoatL10n.sourceText("Computer use history", ko: "컴퓨터 조작 기록", locale: locale),
                    symbol: "desktopcomputer",
                    action: .openComputerUseHistory
                ))
            }
            if snapshot.followAvailable {
                add(.followThread, ThreadMenuEntry(
                    id: "bot-follow",
                    title: GoatL10n.sourceText("Ask a bot to follow…", ko: "봇에게 팔로우 요청…", locale: locale),
                    symbol: "bell",
                    action: .followThread
                ))
                add(.stopFollowing, ThreadMenuEntry(
                    id: "bot-stop-following",
                    title: GoatL10n.sourceText("Stop following", ko: "팔로우 중지", locale: locale),
                    symbol: "bell.slash",
                    action: .stopFollowing
                ))
            }
        }
        return entries
    }

    /// Controls RN would show here whose native destination is not wired yet. The toolbar leaves them out (no dead
    /// buttons); the lane report lists them as waiting on their owning lane.
    public static func waitingDestinations(
        snapshot: ThreadChromeSnapshot,
        layout: ThreadHeaderLayout,
        available: Set<ThreadChromeActionKind>
    ) -> Set<ThreadChromeActionKind> {
        let all = Set(ThreadChromeActionKind.allCases)
        func kinds(_ wired: Set<ThreadChromeActionKind>) -> Set<ThreadChromeActionKind> {
            var shown = Set<ThreadChromeActionKind>()
            for item in items(snapshot: snapshot, layout: layout, available: wired) {
                switch item {
                case .files: shown.insert(.openFiles)
                case .terminalButton, .terminalMenu: shown.insert(.openTerminal)
                case .sideChatFinish: shown.insert(.archiveSideChat)
                case .git, .threadActions: break
                }
            }
            let menus = ThreadGitMenuLogic.menuEntries(snapshot: snapshot, available: wired)
                + (layout.oneTapTerminal ? [] : terminalMenuEntries(snapshot: snapshot, available: wired))
                + threadActionEntries(snapshot: snapshot, layout: layout, available: wired)
            for entry in menus + menus.flatMap({ $0.children ?? [] }) where entry.action != .none {
                shown.insert(entry.action == .gitQuickAction
                    ? ThreadGitMenuLogic.quickIntentKind(for: snapshot) : entry.action.kind)
            }
            if showsNewTask(snapshot: snapshot, layout: layout, available: wired) { shown.insert(.startNewTask) }
            if showsSearchHistory(snapshot: snapshot, available: wired) { shown.insert(.openHistorySearch) }
            return shown
        }
        return kinds(all).subtracting(kinds(available))
    }

    /// RN `boardMenuSubtitle` (`threadBoardEntry.ts:54-64`).
    public static func boardMenuSubtitle(
        needsYou: Int,
        active: Int,
        locale: Locale = Locale(identifier: "en")
    ) -> String? {
        var parts: [String] = []
        if needsYou > 0 {
            parts.append(needsYou == 1
                ? GoatL10n.sourceText("1 needs you", locale: locale) : GoatL10n.sourceText("\(needsYou) need you", locale: locale))
        }
        if active > 0 {
            parts.append(GoatL10n.sourceText("\(active) active", ko: "\(active)개 활성", locale: locale))
        }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    /// RN title: "Side chat" for a side chat, else the thread title (`useSideChatHeader.ts:97-100`).
    /// `threadID` and `firstPrompt` name a thread the host has not titled yet (RN shows the unsent title).
    public static func title(
        snapshot: ThreadChromeSnapshot,
        threadTitle: String,
        threadID: String? = nil,
        firstPrompt: ThreadUnsentTitle.Prompt? = nil,
        locale: Locale = Locale(identifier: "en")
    ) -> String {
        if case .sideChat = snapshot.sideChat {
            return GoatL10n.sourceText("Side chat", ko: "사이드 채팅", locale: locale)
        }
        let trimmed = threadTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        // A thread the host has not titled yet: no title, or its own id where the live client has nothing else.
        let untitled = trimmed.isEmpty || threadID.map { id in
            trimmed == id || trimmed == HostScopedThreadID.rawThreadID(from: id)
        } == true
        guard untitled else { return threadTitle }
        // RN shows the unsent title from the first message (pending-thread-creation.ts:224), and `?? "Thread"` only
        // when there is nothing to derive it from (ThreadRouteScreen.tsx:279, 1196).
        return firstPrompt.map(ThreadUnsentTitle.derive) ?? GoatL10n.sourceText("Thread", locale: locale)
    }

    /// The thread's first user message, as RN derives the unsent title from it.
    public static func firstPrompt(in messages: [ThreadMessageItem]) -> ThreadUnsentTitle.Prompt? {
        messages.first { $0.role == .user }.map { ThreadUnsentTitle.Prompt(text: ThreadUserMessageText.plain($0.quotedText.body), attachmentCount: $0.attachments.count) }
    }

    /// RN subtitle (iOS 26 glass header only): sync label, remote notice, side-chat line, then project · machine
    /// (`ThreadRouteScreen.tsx:616-623,1230-1232`).
    /// RN `headerSubtitle` (`ThreadRouteScreen.tsx:616-623`): the project record's title and the machine. The project
    /// label is the Threads lane's folder label, which is nil for an id or an unknown project (P10T1-06).
    public static func subtitle(snapshot: ThreadChromeSnapshot, projectLabel: String?, machineName: String, title: String? = nil) -> String? {
        if let sync = snapshot.syncLabel {
            // "mac-studio · Offline" under a thread named after mac-studio says "Offline".
            guard let title, sync.hasPrefix("\(title) · ") else { return sync }
            return String(sync.dropFirst(title.count + 3))
        }
        if let remote = snapshot.remoteManagementReason { return remote }
        if case .sideChat(_, _, let line?) = snapshot.sideChat { return line }
        // A thread without a title is named after its project or machine, and the line under it does not repeat that.
        let line = [projectLabel ?? "", machineName].filter { !$0.isEmpty && $0 != title }.joined(separator: " · ")
        return line.isEmpty ? nil : line
    }

    /// The project View PR opens in: the chrome's, else the loaded thread's (RN `useOpenPullRequest.ts:66-72`
    /// reads `thread.projectId`; P10T1-02).
    public static func pullRequestProjectID(snapshot: ThreadChromeSnapshot, threadProjectID: String) -> String? {
        if let id = snapshot.projectId, !id.isEmpty { return id }
        return threadProjectID.isEmpty ? nil : threadProjectID
    }
}
