import Foundation

// MARK: - Git Actions Logic (1:1 port of `packages/goat2-client/runtime/state/gitActions.ts`,
// `apps/mobile/src/features/threads/git/gitPullAvailability.ts`, `gitSheetComponents.tsx`, `packages/shared/src/git.ts`)

public enum ThreadGitActionIconName: String, Sendable, Equatable, Hashable {
    case commit
    case push
    case pr

    public var sfSymbol: String {
        switch self {
        case .commit: return "checkmark.circle"
        case .push: return "arrow.up.circle"
        case .pr: return "arrow.up.right.circle"
        }
    }
}

public enum ThreadGitDialogAction: String, Sendable, Equatable, Hashable {
    case commit
    case push
    case createPR = "create_pr"
}

public enum ThreadGitMenuItemID: String, Sendable, Equatable, Hashable {
    case commit
    case push
    case pr
}

public enum ThreadGitMenuItemKind: String, Sendable, Equatable, Hashable {
    case openDialog = "open_dialog"
    case openPR = "open_pr"
}

public struct ThreadGitActionMenuItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: ThreadGitMenuItemID
    public let label: String
    public let disabled: Bool
    public let icon: ThreadGitActionIconName
    public let kind: ThreadGitMenuItemKind
    public let dialogAction: ThreadGitDialogAction?

    public init(
        id: ThreadGitMenuItemID,
        label: String,
        disabled: Bool,
        icon: ThreadGitActionIconName,
        kind: ThreadGitMenuItemKind,
        dialogAction: ThreadGitDialogAction? = nil
    ) {
        self.id = id
        self.label = label
        self.disabled = disabled
        self.icon = icon
        self.kind = kind
        self.dialogAction = dialogAction
    }
}

public struct ThreadGitSheetMenuRow: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { "\(item.id.rawValue)-\(item.label)" }
    public let item: ThreadGitActionMenuItem
    public let disabledReason: String?
    public let detail: String?

    public var descriptionText: String? {
        disabledReason ?? detail
    }

    public init(item: ThreadGitActionMenuItem, disabledReason: String?, detail: String?) {
        self.item = item
        self.disabledReason = disabledReason
        self.detail = detail
    }
}

public enum GitSheetQuickActionKind: String, Sendable, Equatable, Hashable {
    case runAction = "run_action"
    case runPull = "run_pull"
    case openPR = "open_pr"
    case showHint = "show_hint"
}

public struct GitSheetQuickAction: Sendable, Equatable, Hashable {
    public let label: String
    public let disabled: Bool
    public let kind: GitSheetQuickActionKind
    public let action: ThreadGitStackedAction?
    public let hint: String?

    public init(
        label: String,
        disabled: Bool,
        kind: GitSheetQuickActionKind,
        action: ThreadGitStackedAction? = nil,
        hint: String? = nil
    ) {
        self.label = label
        self.disabled = disabled
        self.kind = kind
        self.action = action
        self.hint = hint
    }

    public var sfSymbol: String {
        switch kind {
        case .runPull: return "arrow.down.circle"
        case .openPR: return "arrow.up.right.circle"
        case .runAction:
            if action == .commit { return "checkmark.circle" }
            if action == .push || action == .commitPush { return "arrow.up.circle" }
            return "arrow.up.right.circle"
        case .showHint:
            return "arrow.up.right.circle"
        }
    }
}

public struct ThreadGitPullLatestRow: Sendable, Equatable, Hashable {
    public let description: String
    public let disabled: Bool

    public init(description: String, disabled: Bool) {
        self.description = description
        self.disabled = disabled
    }
}

public struct ThreadGitDefaultBranchConfirmCopy: Sendable, Equatable, Hashable {
    public let title: String
    public let description: String
    public let continueLabel: String

    public init(title: String, description: String, continueLabel: String) {
        self.title = title
        self.description = description
        self.continueLabel = continueLabel
    }
}

public enum ThreadGitActionsLogic {
    public static let pullUnavailableHint = "Branch is behind upstream. Pull or rebase in a terminal first."
    public static let readOnlySourceControlReason = "This connection cannot change source control."

    public static func canCreateChangeRequest(_ status: ThreadGitStatusSnapshot?) -> Bool {
        status?.sourceControlProviderKind != .unknown
    }

    public static func changeRequestTerminology(for status: ThreadGitStatusSnapshot?) -> ChangeRequestTerminology {
        ChangeRequestTerminology.forProvider(status?.sourceControlProviderKind)
    }

    public static func buildMenuItems(
        status: ThreadGitStatusSnapshot?,
        isBusy: Bool,
        hasOriginRemote: Bool = true
    ) -> [ThreadGitActionMenuItem] {
        guard let status else { return [] }
        let terminology = changeRequestTerminology(for: status)
        let hasBranch = status.refName != nil
        let hasChanges = status.hasWorkingTreeChanges
        let hasOpenPR = status.pr?.state == "open"
        let isBehind = status.behindCount > 0
        let canPushWithoutUpstream = hasOriginRemote && !status.hasUpstream
        let canCommit = !isBusy && hasChanges
        let canPush = !isBusy
            && hasBranch
            && !hasChanges
            && !isBehind
            && status.aheadCount > 0
            && (status.hasUpstream || canPushWithoutUpstream)
        let aheadForPR = status.aheadOfDefaultCount ?? status.aheadCount
        let canCreatePR = canCreateChangeRequest(status)
            && !isBusy
            && hasBranch
            && !hasOpenPR
            && aheadForPR > 0
            && !isBehind
            && (status.hasUpstream || canPushWithoutUpstream)
        let canOpenPR = !isBusy && hasOpenPR

        let prItem: ThreadGitActionMenuItem = hasOpenPR
            ? ThreadGitActionMenuItem(
                id: .pr,
                label: "View \(terminology.shortLabel)",
                disabled: !canOpenPR,
                icon: .pr,
                kind: .openPR
            )
            : ThreadGitActionMenuItem(
                id: .pr,
                label: "Create \(terminology.shortLabel)",
                disabled: !canCreatePR,
                icon: .pr,
                kind: .openDialog,
                dialogAction: .createPR
            )

        return [
            ThreadGitActionMenuItem(
                id: .commit,
                label: "Commit",
                disabled: !canCommit,
                icon: .commit,
                kind: .openDialog,
                dialogAction: .commit
            ),
            ThreadGitActionMenuItem(
                id: .push,
                label: "Push",
                disabled: !canPush,
                icon: .push,
                kind: .openDialog,
                dialogAction: .push
            ),
            prItem,
        ]
    }

    public static func buildSheetMenuRows(
        status: ThreadGitStatusSnapshot?,
        isBusy: Bool
    ) -> [ThreadGitSheetMenuRow] {
        guard let status, status.isRepo else { return [] }
        let hasOriginRemote = status.hasPrimaryRemote
        let canWrite = status.capabilities.canWriteSourceControl
        let items = buildMenuItems(status: status, isBusy: isBusy, hasOriginRemote: hasOriginRemote)
        let terminology = changeRequestTerminology(for: status)

        return items.map { raw in
            let isWriteGated = !canWrite && raw.kind != .openPR
            let item = ThreadGitActionMenuItem(
                id: raw.id,
                label: raw.label,
                disabled: raw.disabled || isWriteGated,
                icon: raw.icon,
                kind: raw.kind,
                dialogAction: raw.dialogAction
            )
            let reason: String? = isWriteGated
                ? readOnlySourceControlReason
                : disabledReason(
                    item: raw,
                    status: status,
                    isBusy: isBusy,
                    hasOriginRemote: hasOriginRemote
                )
            let detail = rowStatusDetail(item: raw, status: status, terminology: terminology)
            return ThreadGitSheetMenuRow(item: item, disabledReason: reason, detail: detail)
        }
    }

    public static func rowStatusDetail(
        item: ThreadGitActionMenuItem,
        status: ThreadGitStatusSnapshot?,
        terminology: ChangeRequestTerminology
    ) -> String? {
        guard let status else { return nil }
        if item.dialogAction == .commit, status.hasWorkingTreeChanges {
            let count = status.workingTreeFiles.count
            return "\(count) file\(count == 1 ? "" : "s") changed"
        }
        if item.dialogAction == .push, status.aheadCount > 0 {
            let ahead = status.aheadCount
            return "\(ahead) commit\(ahead == 1 ? "" : "s") ahead"
        }
        if item.kind == .openPR, let number = status.pr?.number {
            return "\(terminology.shortLabel) #\(number) \(status.pr?.state ?? "open")"
        }
        return nil
    }

    public static func disabledReason(
        item: ThreadGitActionMenuItem,
        status: ThreadGitStatusSnapshot?,
        isBusy: Bool,
        hasOriginRemote: Bool
    ) -> String? {
        guard item.disabled else { return nil }
        if isBusy { return "Git action in progress." }
        guard let status else { return "Git status is unavailable." }

        let hasBranch = status.refName != nil
        let hasChanges = status.hasWorkingTreeChanges
        let hasOpenPR = status.pr?.state == "open"
        let isAhead = status.aheadCount > 0
        let isBehind = status.behindCount > 0
        let terminology = changeRequestTerminology(for: status)

        switch item.id {
        case .commit:
            if !hasChanges {
                return "Worktree is clean. Make changes before committing."
            }
            return "Commit is currently unavailable."

        case .push:
            if !hasBranch {
                return "Detached HEAD: checkout a branch before pushing."
            }
            if hasChanges {
                return "Commit or stash local changes before pushing."
            }
            if isBehind {
                return "Branch is behind upstream. Pull/rebase before pushing."
            }
            if !status.hasUpstream && !hasOriginRemote {
                return #"Add an "origin" remote before pushing."#
            }
            if !isAhead {
                return "No local commits to push."
            }
            return "Push is currently unavailable."

        case .pr:
            if hasOpenPR {
                return "View \(terminology.shortLabel) is currently unavailable."
            }
            if !hasBranch {
                return "Detached HEAD: checkout a branch before creating \(terminology.shortLabelWithArticle)."
            }
            if !status.hasUpstream && !hasOriginRemote {
                return #"Add an "origin" remote before creating \#(terminology.shortLabelWithArticle)."#
            }
            if (status.aheadOfDefaultCount ?? status.aheadCount) <= 0 {
                return "No local commits to include in \(terminology.shortLabelWithArticle)."
            }
            if isBehind {
                return "Branch is behind upstream. Pull/rebase before creating \(terminology.shortLabelWithArticle)."
            }
            return "Create \(terminology.shortLabel) is currently unavailable."
        }
    }

    public static func resolveQuickAction(
        status: ThreadGitStatusSnapshot?,
        isBusy: Bool,
        isDefaultBranch: Bool = false,
        hasOriginRemote: Bool = true
    ) -> GitSheetQuickAction {
        if isBusy {
            return GitSheetQuickAction(label: "Commit", disabled: true, kind: .showHint, hint: "Git action in progress.")
        }
        guard let status else {
            return GitSheetQuickAction(label: "Commit", disabled: true, kind: .showHint, hint: "Git status is unavailable.")
        }

        let hasBranch = status.refName != nil
        let hasChanges = status.hasWorkingTreeChanges
        let hasOpenPR = status.pr?.state == "open"
        let isAhead = status.aheadCount > 0
        let hasDefaultBranchDelta = (status.aheadOfDefaultCount ?? status.aheadCount) > 0
        let isBehind = status.behindCount > 0
        let isDiverged = isAhead && isBehind
        let terminology = changeRequestTerminology(for: status)

        if !hasBranch {
            return GitSheetQuickAction(
                label: "Commit",
                disabled: true,
                kind: .showHint,
                hint: "Create and checkout a branch before pushing or opening \(terminology.shortLabelWithArticle)."
            )
        }

        if hasChanges {
            if isBehind || (!status.hasUpstream && !hasOriginRemote) {
                return GitSheetQuickAction(label: "Commit", disabled: false, kind: .runAction, action: .commit)
            }
            if hasOpenPR || isDefaultBranch || !canCreateChangeRequest(status) {
                return GitSheetQuickAction(label: "Commit & push", disabled: false, kind: .runAction, action: .commitPush)
            }
            return GitSheetQuickAction(
                label: "Commit, push & \(terminology.shortLabel)",
                disabled: false,
                kind: .runAction,
                action: .commitPushPR
            )
        }

        if !status.hasUpstream {
            if !hasOriginRemote {
                if hasOpenPR && !isAhead {
                    return GitSheetQuickAction(label: "View \(terminology.shortLabel)", disabled: false, kind: .openPR)
                }
                return GitSheetQuickAction(
                    label: "Push",
                    disabled: true,
                    kind: .showHint,
                    hint: #"Add an "origin" remote before pushing or creating \#(terminology.shortLabelWithArticle)."#
                )
            }
            if !isAhead {
                if hasOpenPR {
                    return GitSheetQuickAction(label: "View \(terminology.shortLabel)", disabled: false, kind: .openPR)
                }
                return GitSheetQuickAction(label: "Push", disabled: true, kind: .showHint, hint: "No local commits to push.")
            }
            if hasOpenPR || isDefaultBranch || !canCreateChangeRequest(status) {
                return GitSheetQuickAction(label: "Push", disabled: false, kind: .runAction, action: .push)
            }
            return GitSheetQuickAction(label: "Push & create \(terminology.shortLabel)", disabled: false, kind: .runAction, action: .createPR)
        }

        if isDiverged {
            return GitSheetQuickAction(
                label: "Sync branch",
                disabled: true,
                kind: .showHint,
                hint: "Branch has diverged from upstream. Rebase/merge first."
            )
        }

        if isBehind {
            return GitSheetQuickAction(label: "Pull", disabled: false, kind: .runPull)
        }

        if isAhead {
            if hasOpenPR || isDefaultBranch || !canCreateChangeRequest(status) {
                return GitSheetQuickAction(label: "Push", disabled: false, kind: .runAction, action: .push)
            }
            return GitSheetQuickAction(label: "Push & create \(terminology.shortLabel)", disabled: false, kind: .runAction, action: .createPR)
        }

        if hasOpenPR && status.hasUpstream {
            return GitSheetQuickAction(label: "View \(terminology.shortLabel)", disabled: false, kind: .openPR)
        }

        if hasDefaultBranchDelta && !isDefaultBranch && canCreateChangeRequest(status) {
            return GitSheetQuickAction(label: "Create \(terminology.shortLabel)", disabled: false, kind: .runAction, action: .createPR)
        }

        return GitSheetQuickAction(label: "Commit", disabled: true, kind: .showHint, hint: "Branch is up to date. No action needed.")
    }

    public static func pullLatestRow(
        behindCount: Int,
        canWriteSourceControl: Bool,
        busy: Bool,
        isRepo: Bool,
        gitPullSupported: Bool
    ) -> ThreadGitPullLatestRow {
        if !canWriteSourceControl {
            return ThreadGitPullLatestRow(description: readOnlySourceControlReason, disabled: true)
        }
        if !gitPullSupported {
            return ThreadGitPullLatestRow(description: pullUnavailableHint, disabled: true)
        }
        return ThreadGitPullLatestRow(
            description: "\(behindCount) commit\(behindCount == 1 ? "" : "s") behind upstream",
            disabled: busy || !isRepo
        )
    }

    public static func requiresDefaultBranchConfirmation(
        action: ThreadGitStackedAction,
        isDefaultBranch: Bool
    ) -> Bool {
        guard isDefaultBranch else { return false }
        switch action {
        case .push, .createPR, .commitPush, .commitPushPR:
            return true
        case .commit:
            return false
        }
    }

    public static func resolveDefaultBranchActionDialogCopy(
        action: GoatGitConfirmAction,
        branchName: String,
        terminology: ChangeRequestTerminology = .pullRequest
    ) -> ThreadGitDefaultBranchConfirmCopy {
        let includesCommit = action == .commitPush || action == .commitPushPR
        let suffix = #" on "\#(branchName)". You can continue on this branch or create a feature branch and run the same action there."#

        if action == .push || action == .commitPush {
            if includesCommit {
                return ThreadGitDefaultBranchConfirmCopy(
                    title: "Commit & push to default branch?",
                    description: "This action will commit and push changes\(suffix)",
                    continueLabel: "Commit & push to \(branchName)"
                )
            }
            return ThreadGitDefaultBranchConfirmCopy(
                title: "Push to default branch?",
                description: "This action will push local commits\(suffix)",
                continueLabel: "Push to \(branchName)"
            )
        }

        if includesCommit {
            return ThreadGitDefaultBranchConfirmCopy(
                title: "Commit, push & create \(terminology.shortLabel) from default branch?",
                description: "This action will commit, push, and create \(terminology.shortLabelWithArticle)\(suffix)",
                continueLabel: "Commit, push & create \(terminology.shortLabel)"
            )
        }
        return ThreadGitDefaultBranchConfirmCopy(
            title: "Push & create \(terminology.shortLabel) from default branch?",
            description: "This action will push local commits and create \(terminology.shortLabelWithArticle)\(suffix)",
            continueLabel: "Push & create \(terminology.shortLabel)"
        )
    }

    public static func statusSummary(_ status: ThreadGitStatusSnapshot?) -> String {
        guard let status else { return "Loading branch status…" }
        guard status.isRepo else { return "Not a git repository" }

        var parts: [String] = []
        if status.hasWorkingTreeChanges {
            let count = status.workingTreeFiles.count
            parts.append("\(count) file\(count == 1 ? "" : "s") changed")
        } else {
            parts.append("Clean")
        }
        if status.aheadCount > 0 {
            parts.append("\(status.aheadCount) ahead")
        }
        if status.behindCount > 0 {
            parts.append("\(status.behindCount) behind")
        }
        if status.pr?.state == "open", let number = status.pr?.number {
            let terminology = changeRequestTerminology(for: status)
            parts.append("\(terminology.shortLabel) #\(number) open")
        }
        return parts.joined(separator: " · ")
    }

    // MARK: - Branch Name Sanitization (RN `packages/shared/src/git.ts:27-98`)

    public static func sanitizeBranchFragment(_ raw: String) -> String {
        let folded = raw
            .folding(options: [.diacriticInsensitive, .widthInsensitive], locale: Locale(identifier: "en_US_POSIX"))
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
            .replacingOccurrences(of: #"['"`]"#, with: "", options: .regularExpression)
            .replacingOccurrences(of: #"^[./\s_-]+|[./\s_-]+$"#, with: "", options: .regularExpression)

        let cleaned = folded
            .replacingOccurrences(of: #"[^a-z0-9/_-]+"#, with: "-", options: .regularExpression)
            .replacingOccurrences(of: #"/+"#, with: "/", options: .regularExpression)
            .replacingOccurrences(of: #"-+"#, with: "-", options: .regularExpression)
            .replacingOccurrences(of: #"^[./_-]+|[./_-]+$"#, with: "", options: .regularExpression)

        let truncated = String(cleaned.prefix(64))
            .replacingOccurrences(of: #"[./_-]+$"#, with: "", options: .regularExpression)

        return truncated.isEmpty ? "update" : truncated
    }

    public static func sanitizeFeatureBranchName(_ raw: String) -> String {
        let sanitized = sanitizeBranchFragment(raw)
        return sanitized.contains("/") ? sanitized : "feature/\(sanitized)"
    }

    public static func resolveAutoFeatureBranchName(
        existingBranchNames: [String],
        preferredBranch: String? = nil
    ) -> String {
        let preferred = preferredBranch?.trimmingCharacters(in: .whitespacesAndNewlines)
        let baseInput = (preferred?.isEmpty == false ? preferred! : "feature/update")
        let resolvedBase = sanitizeFeatureBranchName(baseInput)
        let existingLower = existingBranchNames.map { $0.lowercased() }
        let existingSet = Set(existingLower)
        let parts = resolvedBase.split(separator: "/").map(String.init)
        var resolved = ""

        for (index, part) in parts.enumerated() {
            let base = resolved.isEmpty ? part : "\(resolved)/\(part)"
            var candidate = base
            var suffix = 2
            while existingSet.contains(candidate)
                || (index == parts.count - 1 && existingLower.contains(where: { $0.hasPrefix("\(candidate)/") })) {
                candidate = "\(base)-\(suffix)"
                suffix += 1
            }
            resolved = candidate
        }

        return resolved
    }

    public static func formatDiffCount(_ value: Int) -> String {
        let formatter = NumberFormatter()
        formatter.numberStyle = .decimal
        formatter.locale = Locale(identifier: "en_US_POSIX")
        return formatter.string(from: NSNumber(value: value)) ?? "\(value)"
    }
}
