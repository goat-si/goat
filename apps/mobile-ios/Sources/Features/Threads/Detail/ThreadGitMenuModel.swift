import Foundation

/// A git action the host runs for the thread (RN `GitStackedAction`).
public enum ThreadGitStackedAction: String, Sendable, Equatable, Hashable {
    case commit
    case push
    case createPR = "create_pr"
    case commitPush = "commit_push"
    case commitPushPR = "commit_push_pr"
}

/// What the Git menu's quick action does (RN `GitQuickAction.kind`, `gitActions.ts:17-23`).
public enum ThreadGitQuickActionKind: Sendable, Equatable, Hashable {
    case runAction(ThreadGitStackedAction)
    case runPull
    case openChangeRequest
    case showHint
}

/// The Git menu's second row (RN `GitQuickAction`).
public struct ThreadGitQuickAction: Sendable, Equatable, Hashable {
    public let label: String
    public let disabled: Bool
    public let kind: ThreadGitQuickActionKind
    public let hint: String?

    public init(label: String, disabled: Bool, kind: ThreadGitQuickActionKind, hint: String? = nil) {
        self.label = label
        self.disabled = disabled
        self.kind = kind
        self.hint = hint
    }
}

/// What tapping the quick action asks for, after RN's checks (`ThreadGitControls.tsx:256-303`).
public enum ThreadGitQuickIntent: Sendable, Equatable, Hashable {
    case none
    case openChangeRequest(url: String)
    case pull
    case run(ThreadGitStackedAction)
    /// The default branch needs a confirmation first (RN navigates to `GitConfirm`).
    case confirm(ThreadGitStackedAction)
    /// A draft on its default branch: RN alerts and stops (`ThreadGitControls.tsx:272-277`).
    case chooseFeatureBranch
    /// View PR without an open change request URL: RN alerts (`ThreadGitControls.tsx:240-246`).
    case noOpenChangeRequest(ChangeRequestTerminology)
}

/// An alert the thread chrome shows itself, with RN's copy.
public struct ThreadChromeAlert: Identifiable, Sendable, Equatable {
    public let title: String
    public let message: String
    public var id: String { title + "|" + message }

    public init(title: String, message: String) {
        self.title = title
        self.message = message
    }

    /// RN `ThreadGitControls.tsx:273-276`.
    public static let chooseFeatureBranch = ThreadChromeAlert(
        title: "Choose a feature branch",
        message: "Switch branches before publishing changes from this draft."
    )

    /// RN `ThreadGitControls.tsx:242-245`.
    public static func noOpenChangeRequest(_ terms: ChangeRequestTerminology) -> ThreadChromeAlert {
        ThreadChromeAlert(title: "No open \(terms.shortLabel)", message: "This branch does not have an open \(terms.singular).")
    }

    /// RN `ThreadGitControls.tsx:248-252`.
    public static func unableToOpenChangeRequest(_ terms: ChangeRequestTerminology) -> ThreadChromeAlert {
        ThreadChromeAlert(title: "Unable to open \(terms.shortLabel)", message: "The \(terms.singular) could not be opened.")
    }
}

/// RN `GIT_PULL_UNAVAILABLE_HINT` (`git/gitPullAvailability.ts:9`).
public let threadGitPullUnavailableHint = "Branch is behind upstream. Pull or rebase in a terminal first."

/// Pure port of the thread header's Git rules (RN `ThreadGitControls.tsx`, `ThreadGitControls.logic.ts`,
/// `packages/goat2-client/runtime/state/gitActions.ts`).
public enum ThreadGitMenuLogic {
    /// RN `compactMenuStatus` (`ThreadGitControls.tsx:42-70`).
    public static func compactMenuStatus(_ status: ThreadGitStatusSummary?) -> String {
        guard let status else { return "Checking status" }
        guard status.isRepo else { return "Not a repo" }
        var parts: [String] = []
        if status.hasWorkingTreeChanges {
            parts.append("\(status.changedFileCount) changed")
        } else if status.aheadCount == 0 && status.behindCount == 0 {
            parts.append("Clean")
        }
        if status.aheadCount > 0 { parts.append("\(status.aheadCount) ahead") }
        if status.behindCount > 0 { parts.append("\(status.behindCount) behind") }
        if let pr = status.openChangeRequest {
            parts.append("\(status.terminology.shortLabel) #\(pr.number)")
        }
        return parts.joined(separator: " · ")
    }

    /// RN `compactMenuBranchLabel`: middle truncation at 24 (`ThreadGitControls.logic.ts:9-23`).
    public static func compactMenuBranchLabel(_ branch: String) -> String {
        let maxLength = 24
        let characters = Array(branch)
        guard characters.count > maxLength else { return branch }
        let headLength = Int((Double(maxLength - 1) / 2).rounded(.up))
        let tailLength = (maxLength - 1) / 2
        return String(characters.prefix(headLength)) + "…" + String(characters.suffix(tailLength))
    }

    /// RN `currentBranchLabel` (`ThreadGitControls.tsx:190`).
    public static func branchLabel(_ snapshot: ThreadChromeSnapshot) -> String {
        snapshot.gitStatus?.refName ?? snapshot.currentBranch ?? "Detached HEAD"
    }

    /// RN `resolveQuickAction` (`gitActions.ts:119-262`), line for line.
    public static func resolveQuickAction(
        status: ThreadGitStatusSummary?,
        isBusy: Bool,
        isDefaultBranch: Bool,
        hasOriginRemote: Bool
    ) -> ThreadGitQuickAction {
        if isBusy {
            return ThreadGitQuickAction(label: "Commit", disabled: true, kind: .showHint, hint: "Git action in progress.")
        }
        guard let status else {
            return ThreadGitQuickAction(label: "Commit", disabled: true, kind: .showHint, hint: "Git status is unavailable.")
        }
        let terms = status.terminology
        let hasOpenPR = status.openChangeRequest != nil
        let isAhead = status.aheadCount > 0
        let isBehind = status.behindCount > 0
        let hasDefaultBranchDelta = (status.aheadOfDefaultCount ?? status.aheadCount) > 0
        let prefersPlainPush = hasOpenPR || isDefaultBranch || !status.canCreateChangeRequest
        let viewPR = ThreadGitQuickAction(label: "View \(terms.shortLabel)", disabled: false, kind: .openChangeRequest)

        guard status.refName != nil else {
            return ThreadGitQuickAction(
                label: "Commit", disabled: true, kind: .showHint,
                hint: "Create and checkout a branch before pushing or opening \(terms.shortLabelWithArticle)."
            )
        }
        if status.hasWorkingTreeChanges {
            if isBehind || (!status.hasUpstream && !hasOriginRemote) {
                return ThreadGitQuickAction(label: "Commit", disabled: false, kind: .runAction(.commit))
            }
            if prefersPlainPush {
                return ThreadGitQuickAction(label: "Commit & push", disabled: false, kind: .runAction(.commitPush))
            }
            return ThreadGitQuickAction(
                label: "Commit, push & \(terms.shortLabel)", disabled: false, kind: .runAction(.commitPushPR)
            )
        }
        if !status.hasUpstream {
            if !hasOriginRemote {
                if hasOpenPR && !isAhead { return viewPR }
                return ThreadGitQuickAction(
                    label: "Push", disabled: true, kind: .showHint,
                    hint: "Add an \"origin\" remote before pushing or creating \(terms.shortLabelWithArticle)."
                )
            }
            if !isAhead {
                if hasOpenPR { return viewPR }
                return ThreadGitQuickAction(label: "Push", disabled: true, kind: .showHint, hint: "No local commits to push.")
            }
            if prefersPlainPush {
                return ThreadGitQuickAction(label: "Push", disabled: false, kind: .runAction(.push))
            }
            return ThreadGitQuickAction(label: "Push & create \(terms.shortLabel)", disabled: false, kind: .runAction(.createPR))
        }
        if isAhead && isBehind {
            return ThreadGitQuickAction(
                label: "Sync branch", disabled: true, kind: .showHint,
                hint: "Branch has diverged from upstream. Rebase/merge first."
            )
        }
        if isBehind {
            return ThreadGitQuickAction(label: "Pull", disabled: false, kind: .runPull)
        }
        if isAhead {
            if prefersPlainPush {
                return ThreadGitQuickAction(label: "Push", disabled: false, kind: .runAction(.push))
            }
            return ThreadGitQuickAction(label: "Push & create \(terms.shortLabel)", disabled: false, kind: .runAction(.createPR))
        }
        if hasOpenPR { return viewPR }
        if hasDefaultBranchDelta && !isDefaultBranch && status.canCreateChangeRequest {
            return ThreadGitQuickAction(label: "Create \(terms.shortLabel)", disabled: false, kind: .runAction(.createPR))
        }
        return ThreadGitQuickAction(
            label: "Commit", disabled: true, kind: .showHint, hint: "Branch is up to date. No action needed."
        )
    }

    /// The quick action the header shows: RN's repo check, pull gate (`ThreadGitControls.tsx:101-109`) and write gate
    /// (`ThreadGitControls.tsx:196-219`).
    public static func quickAction(for snapshot: ThreadChromeSnapshot) -> ThreadGitQuickAction {
        let status = snapshot.gitStatus
        if status?.isRepo == false {
            return ThreadGitQuickAction(
                label: "Git unavailable", disabled: true, kind: .showHint,
                hint: "This workspace is not a git repository."
            )
        }
        var action = resolveQuickAction(
            status: status,
            isBusy: snapshot.gitOperationLabel != nil,
            isDefaultBranch: status?.isDefaultRef ?? false,
            hasOriginRemote: status?.hasPrimaryRemote ?? false
        )
        if action.kind == .runPull && !snapshot.gitPullSupported {
            action = ThreadGitQuickAction(label: action.label, disabled: true, kind: action.kind, hint: threadGitPullUnavailableHint)
        }
        let writes: Bool
        switch action.kind {
        case .runPull, .runAction: writes = true
        case .openChangeRequest, .showHint: writes = false
        }
        let disabledReason = snapshot.gitWriteDisabledReason
            ?? (snapshot.canWriteSourceControl ? nil : "This connection cannot change source control.")
        if writes, let disabledReason {
            action = ThreadGitQuickAction(label: action.label, disabled: true, kind: action.kind, hint: disabledReason)
        }
        return action
    }

    /// RN `quickActionHint` (`ThreadGitControls.tsx:221-223`).
    public static func quickActionHint(_ action: ThreadGitQuickAction) -> String? {
        action.disabled ? (action.hint ?? "This action is unavailable.") : nil
    }

    /// RN `quickActionIcon` (`ThreadGitControls.tsx:225-234`).
    public static func quickActionSymbol(_ action: ThreadGitQuickAction) -> String {
        switch action.kind {
        case .runPull: return "arrow.down.circle"
        case .openChangeRequest: return "arrow.up.right.circle"
        case .runAction(.commit): return "checkmark.circle"
        case .runAction(.push), .runAction(.commitPush): return "arrow.up.circle"
        case .runAction, .showHint: return "arrow.up.right.circle"
        }
    }

    /// RN `requiresDefaultBranchConfirmation` (`gitActions.ts:327-338`).
    public static func requiresDefaultBranchConfirmation(_ action: ThreadGitStackedAction, isDefaultBranch: Bool) -> Bool {
        guard isDefaultBranch else { return false }
        return action != .commit
    }

    /// RN `runQuickAction` + `runActionWithPrompt` (`ThreadGitControls.tsx:256-303`).
    public static func quickIntent(for snapshot: ThreadChromeSnapshot) -> ThreadGitQuickIntent {
        let action = quickAction(for: snapshot)
        guard !action.disabled else { return .none }
        switch action.kind {
        case .showHint:
            return .none
        case .openChangeRequest:
            guard let url = snapshot.gitStatus?.openChangeRequest?.url, !url.isEmpty else {
                return .noOpenChangeRequest(snapshot.gitStatus?.terminology ?? .pullRequest)
            }
            return .openChangeRequest(url: url)
        case .runPull:
            return .pull
        case .runAction(let stacked):
            guard snapshot.canWriteSourceControl else { return .none }
            let isDefault = snapshot.gitStatus?.isDefaultRef ?? false
            if snapshot.gitStatus?.refName != nil && requiresDefaultBranchConfirmation(stacked, isDefaultBranch: isDefault) {
                return snapshot.hasThread ? .confirm(stacked) : .chooseFeatureBranch
            }
            return .run(stacked)
        }
    }

    /// The Git menu (RN `ThreadGitControls.tsx:443-504`). Entries whose destination is not wired are left out.
    public static func menuEntries(
        snapshot: ThreadChromeSnapshot,
        available: Set<ThreadChromeActionKind>
    ) -> [ThreadMenuEntry] {
        let isRepo = snapshot.gitStatus?.isRepo ?? true
        let afterFirstMessage = "Available after the first message"
        let quick = quickAction(for: snapshot)
        var entries = [
            ThreadMenuEntry(
                id: "git-branch",
                title: compactMenuBranchLabel(branchLabel(snapshot)),
                subtitle: compactMenuStatus(snapshot.gitStatus),
                symbol: "point.topleft.down.curvedto.point.bottomright.up",
                disabled: true,
                action: .none
            ),
        ]
        if quick.disabled || available.contains(quickIntentKind(for: snapshot)) {
            entries.append(ThreadMenuEntry(
                id: "git-quick-action",
                title: quick.label,
                subtitle: quickActionHint(quick),
                symbol: quickActionSymbol(quick),
                disabled: quick.disabled,
                action: .gitQuickAction
            ))
        }
        if available.contains(.openReview) {
            entries.append(ThreadMenuEntry(
                id: "git-review",
                title: "Review changes",
                subtitle: snapshot.hasThread ? "Turn diffs and worktree changes" : afterFirstMessage,
                symbol: "text.bubble",
                disabled: !isRepo || !snapshot.hasThread,
                action: .openReview
            ))
        }
        if snapshot.mergeBackAvailable && available.contains(.mergeBack) {
            entries.append(ThreadMenuEntry(
                id: "git-merge-back",
                title: "Merge back to source",
                subtitle: "Bring this thread's latest turn into its source",
                symbol: "arrow.triangle.merge",
                action: .mergeBack
            ))
        }
        if available.contains(.openGitOverview) {
            entries.append(ThreadMenuEntry(
                id: "git-more",
                title: "More",
                subtitle: snapshot.hasThread ? "Commit, files, branches" : afterFirstMessage,
                symbol: "ellipsis",
                disabled: !snapshot.hasThread,
                action: .openGitOverview
            ))
        }
        return entries
    }

    /// The destination an enabled quick action needs.
    static func quickIntentKind(for snapshot: ThreadChromeSnapshot) -> ThreadChromeActionKind {
        switch quickIntent(for: snapshot) {
        case .none, .chooseFeatureBranch, .noOpenChangeRequest: return .gitQuickAction
        case .openChangeRequest: return .openChangeRequest
        case .pull: return .pullBranch
        case .run: return .runGitAction
        case .confirm: return .confirmGitAction
        }
    }
}
