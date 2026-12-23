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

    /// A folder can be published while it has a branch and no remote. The host refuses anything else.
    public static func canPublish(_ status: ThreadGitStatusSnapshot?) -> Bool {
        guard let status else { return false }
        return status.isRepo && !status.hasPrimaryRemote && status.refName != nil && status.capabilities.canWriteSourceControl
    }

    public static func changeRequestTerminology(for status: ThreadGitStatusSnapshot?) -> ChangeRequestTerminology {
        ChangeRequestTerminology.forProvider(status?.sourceControlProviderKind)
    }

    public static func buildMenuItems(
        status: ThreadGitStatusSnapshot?,
        isBusy: Bool,
        hasOriginRemote: Bool = true,
        locale: Locale = GoatL10n.activeLocale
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
                label: GitL10n.viewShortLabel(terminology.shortLabel, locale: locale),
                disabled: !canOpenPR,
                icon: .pr,
                kind: .openPR
            )
            : ThreadGitActionMenuItem(
                id: .pr,
                label: GitL10n.createShortLabel(terminology.shortLabel, locale: locale),
                disabled: !canCreatePR,
                icon: .pr,
                kind: .openDialog,
                dialogAction: .createPR
            )

        return [
            ThreadGitActionMenuItem(
                id: .commit,
                label: GitL10n.actionCommit(locale: locale),
                disabled: !canCommit,
                icon: .commit,
                kind: .openDialog,
                dialogAction: .commit
            ),
            ThreadGitActionMenuItem(
                id: .push,
                label: GitL10n.actionPush(locale: locale),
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
        isBusy: Bool,
        locale: Locale = GoatL10n.activeLocale
    ) -> [ThreadGitSheetMenuRow] {
        guard let status, status.isRepo else { return [] }
        let hasOriginRemote = status.hasPrimaryRemote
        let canWrite = status.capabilities.canWriteSourceControl
        let items = buildMenuItems(status: status, isBusy: isBusy, hasOriginRemote: hasOriginRemote, locale: locale)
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
                ? GitL10n.readOnlySourceControlReason(locale: locale)
                : disabledReason(
                    item: raw,
                    status: status,
                    isBusy: isBusy,
                    hasOriginRemote: hasOriginRemote,
                    locale: locale
                )
            let detail = rowStatusDetail(item: raw, status: status, terminology: terminology, locale: locale)
            return ThreadGitSheetMenuRow(item: item, disabledReason: reason, detail: detail)
        }
    }

    public static func rowStatusDetail(
        item: ThreadGitActionMenuItem,
        status: ThreadGitStatusSnapshot?,
        terminology: ChangeRequestTerminology,
        locale: Locale = GoatL10n.activeLocale
    ) -> String? {
        guard let status else { return nil }
        if item.dialogAction == .commit, status.hasWorkingTreeChanges {
            return GitL10n.filesChanged(status.workingTreeFiles.count, locale: locale)
        }
        if item.dialogAction == .push, status.aheadCount > 0 {
            return GitL10n.commitsAhead(status.aheadCount, locale: locale)
        }
        if item.kind == .openPR, let number = status.pr?.number {
            let stateText = (status.pr?.state == nil || status.pr?.state == "open")
                ? GitL10n.statusOpen(locale: locale)
                : (status.pr?.state ?? GitL10n.statusOpen(locale: locale))
            return "\(terminology.shortLabel) #\(number) \(stateText)"
        }
        return nil
    }

    public static func disabledReason(
        item: ThreadGitActionMenuItem,
        status: ThreadGitStatusSnapshot?,
        isBusy: Bool,
        hasOriginRemote: Bool,
        locale: Locale = GoatL10n.activeLocale
    ) -> String? {
        guard item.disabled else { return nil }
        if isBusy { return GitL10n.actionInProgress(locale: locale) }
        guard let status else { return GitL10n.statusUnavailable(locale: locale) }

        let hasBranch = status.refName != nil
        let hasChanges = status.hasWorkingTreeChanges
        let hasOpenPR = status.pr?.state == "open"
        let isAhead = status.aheadCount > 0
        let isBehind = status.behindCount > 0
        let terminology = changeRequestTerminology(for: status)

        switch item.id {
        case .commit:
            if !hasChanges {
                return GitL10n.worktreeCleanBeforeCommit(locale: locale)
            }
            return GitL10n.commitUnavailable(locale: locale)

        case .push:
            if !hasBranch {
                return GitL10n.detachedHeadBeforePush(locale: locale)
            }
            if hasChanges {
                return GitL10n.commitOrStashBeforePush(locale: locale)
            }
            if isBehind {
                return GitL10n.behindBeforePush(locale: locale)
            }
            if !status.hasUpstream && !hasOriginRemote {
                return GitL10n.addOriginBeforePush(locale: locale)
            }
            if !isAhead {
                return GitL10n.noLocalCommitsToPush(locale: locale)
            }
            return GitL10n.pushUnavailable(locale: locale)

        case .pr:
            if hasOpenPR {
                return GitL10n.viewPRUnavailable(terminology.shortLabel, locale: locale)
            }
            if !hasBranch {
                return GitL10n.detachedHeadBeforePR(terminology.shortLabelWithArticle, locale: locale)
            }
            if !status.hasUpstream && !hasOriginRemote {
                return GitL10n.addOriginBeforePR(terminology.shortLabelWithArticle, locale: locale)
            }
            if (status.aheadOfDefaultCount ?? status.aheadCount) <= 0 {
                return GitL10n.noLocalCommitsForPR(terminology.shortLabelWithArticle, locale: locale)
            }
            if isBehind {
                return GitL10n.behindBeforePR(terminology.shortLabelWithArticle, locale: locale)
            }
            return GitL10n.createPRUnavailable(terminology.shortLabel, locale: locale)
        }
    }

    public static func resolveQuickAction(
        status: ThreadGitStatusSnapshot?,
        isBusy: Bool,
        isDefaultBranch: Bool = false,
        hasOriginRemote: Bool = true,
        locale: Locale = GoatL10n.activeLocale
    ) -> GitSheetQuickAction {
        if isBusy {
            return GitSheetQuickAction(
                label: GitL10n.actionCommit(locale: locale),
                disabled: true,
                kind: .showHint,
                hint: GitL10n.actionInProgress(locale: locale)
            )
        }
        guard let status else {
            return GitSheetQuickAction(
                label: GitL10n.actionCommit(locale: locale),
                disabled: true,
                kind: .showHint,
                hint: GitL10n.statusUnavailable(locale: locale)
            )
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
                label: GitL10n.actionCommit(locale: locale),
                disabled: true,
                kind: .showHint,
                hint: GitL10n.createAndCheckoutBeforePushOrPR(terminology.shortLabelWithArticle, locale: locale)
            )
        }

        if hasChanges {
            if isBehind || (!status.hasUpstream && !hasOriginRemote) {
                return GitSheetQuickAction(label: GitL10n.actionCommit(locale: locale), disabled: false, kind: .runAction, action: .commit)
            }
            if hasOpenPR || isDefaultBranch || !canCreateChangeRequest(status) {
                return GitSheetQuickAction(label: GitL10n.commitAndPush(locale: locale), disabled: false, kind: .runAction, action: .commitPush)
            }
            return GitSheetQuickAction(
                label: GitL10n.commitPushAndPR(terminology.shortLabel, locale: locale),
                disabled: false,
                kind: .runAction,
                action: .commitPushPR
            )
        }

        if !status.hasUpstream {
            if !hasOriginRemote {
                if hasOpenPR && !isAhead {
                    return GitSheetQuickAction(label: GitL10n.viewShortLabel(terminology.shortLabel, locale: locale), disabled: false, kind: .openPR)
                }
                return GitSheetQuickAction(
                    label: GitL10n.actionPush(locale: locale),
                    disabled: true,
                    kind: .showHint,
                    hint: GitL10n.addOriginBeforePushOrPR(terminology.shortLabelWithArticle, locale: locale)
                )
            }
            if !isAhead {
                if hasOpenPR {
                    return GitSheetQuickAction(label: GitL10n.viewShortLabel(terminology.shortLabel, locale: locale), disabled: false, kind: .openPR)
                }
                return GitSheetQuickAction(label: GitL10n.actionPush(locale: locale), disabled: true, kind: .showHint, hint: GitL10n.noLocalCommitsToPush(locale: locale))
            }
            if hasOpenPR || isDefaultBranch || !canCreateChangeRequest(status) {
                return GitSheetQuickAction(label: GitL10n.actionPush(locale: locale), disabled: false, kind: .runAction, action: .push)
            }
            return GitSheetQuickAction(label: GitL10n.pushAndCreatePR(terminology.shortLabel, locale: locale), disabled: false, kind: .runAction, action: .createPR)
        }

        if isDiverged {
            return GitSheetQuickAction(
                label: GitL10n.syncBranch(locale: locale),
                disabled: true,
                kind: .showHint,
                hint: GitL10n.divergedFromUpstream(locale: locale)
            )
        }

        if isBehind {
            return GitSheetQuickAction(label: GitL10n.actionPull(locale: locale), disabled: false, kind: .runPull)
        }

        if isAhead {
            if hasOpenPR || isDefaultBranch || !canCreateChangeRequest(status) {
                return GitSheetQuickAction(label: GitL10n.actionPush(locale: locale), disabled: false, kind: .runAction, action: .push)
            }
            return GitSheetQuickAction(label: GitL10n.pushAndCreatePR(terminology.shortLabel, locale: locale), disabled: false, kind: .runAction, action: .createPR)
        }

        if hasOpenPR && status.hasUpstream {
            return GitSheetQuickAction(label: GitL10n.viewShortLabel(terminology.shortLabel, locale: locale), disabled: false, kind: .openPR)
        }

        if hasDefaultBranchDelta && !isDefaultBranch && canCreateChangeRequest(status) {
            return GitSheetQuickAction(label: GitL10n.createShortLabel(terminology.shortLabel, locale: locale), disabled: false, kind: .runAction, action: .createPR)
        }

        return GitSheetQuickAction(label: GitL10n.actionCommit(locale: locale), disabled: true, kind: .showHint, hint: GitL10n.branchUpToDate(locale: locale))
    }

    public static func pullLatestRow(
        behindCount: Int,
        canWriteSourceControl: Bool,
        busy: Bool,
        isRepo: Bool,
        gitPullSupported: Bool,
        locale: Locale = GoatL10n.activeLocale
    ) -> ThreadGitPullLatestRow {
        if !canWriteSourceControl {
            return ThreadGitPullLatestRow(description: GitL10n.readOnlySourceControlReason(locale: locale), disabled: true)
        }
        if !gitPullSupported {
            return ThreadGitPullLatestRow(description: GitL10n.pullUnavailableHint(locale: locale), disabled: true)
        }
        return ThreadGitPullLatestRow(
            description: GitL10n.commitsBehindUpstream(behindCount, locale: locale),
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
        terminology: ChangeRequestTerminology = .pullRequest,
        locale: Locale = GoatL10n.activeLocale
    ) -> ThreadGitDefaultBranchConfirmCopy {
        GitL10n.defaultBranchConfirmCopy(
            action: action,
            branchName: branchName,
            terminology: terminology,
            locale: locale
        )
    }

    public static func statusSummary(
        _ status: ThreadGitStatusSnapshot?,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        guard let status else { return GitL10n.loadingBranchStatus(locale: locale) }
        guard status.isRepo else { return GitL10n.notAGitRepository(locale: locale) }

        var parts: [String] = []
        if status.hasWorkingTreeChanges {
            parts.append(GitL10n.filesChanged(status.workingTreeFiles.count, locale: locale))
        } else {
            parts.append(GitL10n.cleanStatus(locale: locale))
        }
        if status.aheadCount > 0 {
            parts.append(GitL10n.aheadCount(status.aheadCount, locale: locale))
        }
        if status.behindCount > 0 {
            parts.append(GitL10n.behindCount(status.behindCount, locale: locale))
        }
        if status.pr?.state == "open", let number = status.pr?.number {
            let terminology = changeRequestTerminology(for: status)
            parts.append("\(terminology.shortLabel) #\(number) \(GitL10n.statusOpen(locale: locale))")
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
        value.formatted(.number.locale(Locale(identifier: "en_US_POSIX")))
    }
}
