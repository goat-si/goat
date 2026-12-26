import Foundation

/// What a row's swipe or long-press menu does.
public enum ThreadRowAction: Hashable, Sendable {
    case settle
    case unsettle
    case archive
    case unsnooze
    case snooze(until: Date)
    case snoozeFor(minutes: Int)
    case customSnooze
    case stop
    case markRead
    /// RN `handleAcknowledgeWoke`: the Woke label's tap.
    case dismissWoke
    case pin
    case unpin
    case arrange
    case moveUp
    case moveDown
    case rename
    case regenerateTitle
    case markUnread
    case turnIntoProject
    case autoSettle(enabled: Bool)
    case delete
    case copyThread
    case copyThreadID
    case newThreadOnBranch
    /// Web `sidebar.move.under` and `sidebar.move.top` (`useThreadParent.tsx:41`).
    case moveUnderThread
    case moveToTopLevel
    /// Web `threadMenu.moveToProject` (`projectMove.tsx`).
    case moveToProject
    case setGroupMembership(groupID: String, included: Bool)
    case newGroupWithThread
    case fork(newWorktree: Bool)
}

extension ThreadRowAction {
    /// When this action wakes the thread, if it snoozes it.
    func snoozeUntil(now: Date) -> Date? {
        switch self {
        case .snooze(let until): return until
        case .snoozeFor(let minutes): return now.addingTimeInterval(Double(minutes) * 60)
        default: return nil
        }
    }
}

extension ThreadRowMenuEntry {
    /// A duration shows no clock time: it counts from the pick, and the menu may have been built well before that.
    static func snoozeChoices(_ presets: [ThreadListSnoozePreset]) -> [ThreadRowMenuEntry] {
        presets.map { preset in
            ThreadRowMenuEntry(
                preset.label, preset.minutes.map { .snoozeFor(minutes: $0) } ?? .snooze(until: preset.until),
                subtitle: preset.minutes == nil ? preset.whenLabel : nil
            )
        }
    }
}

/// One long-press menu row; `children` makes it a submenu (Snooze, Auto-settle behavior).
public struct ThreadRowMenuEntry: Identifiable, Equatable, Sendable {
    public let action: ThreadRowAction?
    public let title: String
    public var subtitle: String?
    public var systemImage: String?
    public var destructive = false
    public var disabled = false
    public var checked = false
    public var children: [ThreadRowMenuEntry] = []

    /// The Snooze submenu ends with the custom choice, whatever its title says in the app's language.
    var isSnoozeMenu: Bool { action == nil && children.contains { $0.action == .customSnooze } }

    public var id: String { "\(title)|\(action.map { "\($0)" } ?? "menu")" }

    init(_ title: String, _ action: ThreadRowAction?, image: String? = nil, subtitle: String? = nil,
         destructive: Bool = false, disabled: Bool = false, checked: Bool = false,
         children: [ThreadRowMenuEntry] = []) {
        self.title = title
        self.action = action
        self.systemImage = image
        self.subtitle = subtitle
        self.destructive = destructive
        self.disabled = disabled
        self.checked = checked
        self.children = children
    }
}

public struct ThreadRowSwipeAction: Equatable, Sendable {
    public let action: ThreadRowAction
    public let label: String
    public let systemImage: String
    public let destructive: Bool
    public let accessibilityLabel: String
}

/// RN swipes left only: the primary action full-swipes, Snooze opens `Snooze until` (`thread-list-v2-items.tsx:888-966`).
public struct ThreadRowSwipe: Equatable, Sendable {
    public let primary: ThreadRowSwipeAction?
    public let snooze: [ThreadRowMenuEntry]?

    public var isEmpty: Bool { primary == nil && snooze == nil }
}

public struct ThreadRowActionContext: Sendable {
    public var row: ThreadListRowModel
    public var capabilities: ThreadListCapabilities
    public var calls: Set<ThreadListCall>
    public var presets: [ThreadListSnoozePreset]
    public var workingShelfEnabled: Bool
    /// The Arrange threads sheet and the new-thread draft are destinations; nil hides their rows.
    public var canOpenArrangement: Bool
    public var canStartThreadOnBranch: Bool
    /// Moving under another thread: the client serves it and the row can move (`ThreadParentRules`).
    public var canSetParent = false
    public var hasDisplayParent = false
    /// The thread's computer moves threads between projects for this phone.
    public var canMoveToProject = false
    /// The thread's machine's groups, and whether it can keep a new one.
    public var groups: [ThreadRowGroupOption] = []
    public var canCreateGroup = false
    /// The computer can fork this thread, and can put the fork in a worktree of its own.
    public var canFork = false
    public var canForkIntoWorktree = false
    public var locale: Locale = GoatL10n.activeLocale

    public init(row: ThreadListRowModel, capabilities: ThreadListCapabilities, calls: Set<ThreadListCall>,
                presets: [ThreadListSnoozePreset] = [], workingShelfEnabled: Bool = true,
                canOpenArrangement: Bool = false, canStartThreadOnBranch: Bool = false) {
        self.row = row
        self.capabilities = capabilities
        self.calls = calls
        self.presets = presets
        self.workingShelfEnabled = workingShelfEnabled
        self.canOpenArrangement = canOpenArrangement
        self.canStartThreadOnBranch = canStartThreadOnBranch
    }

    func localized(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: locale) }

    var thread: ThreadSummary { row.thread }
    var life: ThreadListLifecycle { row.lifecycle }
    var settlementSupported: Bool { capabilities.contains(.settlement) }
    /// RN `canUnsettle`: a slim row, or a settled thread Priority lifted to a card.
    var canUnsettle: Bool { row.variant == .slim || (settlementSupported && life.settled) }
    var snoozable: Bool {
        capabilities.contains(.snooze) && life.canSnooze && calls.contains(.snooze)
    }
    var runtimeActive: Bool { thread.runState == .running || thread.runState == .needsApproval }
    /// RN `triageOnly`: operate scope not answered yet.
    var triageOnly: Bool { !life.canOperate && life.operateScopePending }
    var canStopRemote: Bool { life.isRemote && life.canOperate && runtimeActive }
    /// A thread another one started. A main thread is stopped inside it (Web threadMenu.ts:174).
    var canStopChild: Bool {
        !life.isRemote && life.canOperate && runtimeActive && !(thread.parentThreadID ?? "").trimmingCharacters(in: .whitespaces).isEmpty
    }
    /// RN `handleAcknowledgeWoke` visits the thread at its wake (`thread-list-v2-items.tsx:562-569`); native offers
    /// the tap only where the read call exists and this connection may operate the thread.
    var canDismissWoke: Bool {
        ThreadRowVoiceOver.showsWoke(row) && life.canOperate && calls.contains(.markRead)
    }
    var canMarkRemoteRead: Bool {
        // RN `isUnread || showsWoke`, both only on a ready row (`thread-list-v2-items.tsx:481-486,601`).
        life.isRemote && life.canOperate && (ThreadRowVoiceOver.isUnread(row) || ThreadRowVoiceOver.showsWoke(row))
            && calls.contains(.markRead)
    }
}

/// Pure port of the row's swipe and menu branches (`threadListV2.ts:126-149`, `thread-list-v2-items.tsx:643-860,1374-1430`).
/// An entry whose client call is missing is left out, as the lane brief requires.
public enum ThreadRowActionResolver {
    /// RN `TRIAGE_MENU_ACTION_IDS` (`thread-list-v2-items.tsx:118`).
    static func isTriage(_ action: ThreadRowAction?) -> Bool {
        switch action {
        case .settle?, .unsettle?, .unsnooze?: return true
        default: return false
        }
    }

    public static func swipe(_ ctx: ThreadRowActionContext) -> ThreadRowSwipe {
        let swipe = localOrRemoteSwipe(ctx)
        guard !ctx.life.isRemote, !ctx.life.canOperate else { return swipe }
        // RN `canSwipe` (`:965-967`): without operate scope only a triage primary keeps the swipe.
        guard ctx.triageOnly, isTriage(swipe.primary?.action) else { return ThreadRowSwipe(primary: nil, snooze: nil) }
        return swipe
    }

    private static func localOrRemoteSwipe(_ ctx: ThreadRowActionContext) -> ThreadRowSwipe {
        let title = GoatThreadTitle.display(ctx.thread.title)
        if ctx.life.isRemote {
            if ctx.canStopRemote {
                return ThreadRowSwipe(primary: ThreadRowSwipeAction(
                    action: .stop, label: ctx.localized("Stop"), systemImage: "stop.fill", destructive: true,
                    accessibilityLabel: ctx.localized("Stop \(title)")), snooze: nil)
            }
            if ctx.canMarkRemoteRead {
                return ThreadRowSwipe(primary: ThreadRowSwipeAction(
                    action: .markRead, label: GoatL10n.string(forKey: "threads_read", defaultValue: "Read", locale: ctx.locale), systemImage: "checkmark", destructive: false,
                    accessibilityLabel: ctx.localized("Mark \(title) as read")), snooze: nil)
            }
            return ThreadRowSwipe(primary: nil, snooze: nil)
        }
        if ctx.row.snoozed {
            let wake = ctx.calls.contains(.unsnooze) ? ThreadRowSwipeAction(
                action: .unsnooze, label: ctx.localized("Wake"), systemImage: "clock", destructive: false,
                accessibilityLabel: ctx.localized("Wake \(title) now")) : nil
            return ThreadRowSwipe(primary: wake, snooze: nil)
        }
        let primary: ThreadRowSwipeAction?
        if !ctx.settlementSupported {
            primary = ThreadRowSwipeAction(action: .archive, label: ctx.localized("Archive"), systemImage: "archivebox",
                                           destructive: false, accessibilityLabel: ctx.localized("Archive \(title)"))
        } else if ctx.canUnsettle {
            primary = ctx.calls.contains(.unsettle) ? ThreadRowSwipeAction(
                action: .unsettle, label: ctx.localized("Un-settle"), systemImage: "arrow.uturn.backward", destructive: false,
                accessibilityLabel: ctx.localized("Un-settle \(title)")) : nil
        } else {
            primary = ctx.calls.contains(.settle) ? ThreadRowSwipeAction(
                action: .settle, label: ctx.localized("Settle"), systemImage: "checkmark", destructive: false,
                accessibilityLabel: ctx.localized("Settle \(title)")) : nil
        }
        return ThreadRowSwipe(primary: primary, snooze: ctx.snoozable ? snoozeEntries(ctx) : nil)
    }

    public static func menu(_ ctx: ThreadRowActionContext) -> [ThreadRowMenuEntry] {
        let entries = fullMenu(ctx)
        guard !ctx.life.isRemote, !ctx.life.canOperate else { return entries }
        // RN renders a local row it cannot swipe with no menu at all (`:1434-1449`), and a triage row's menu
        // keeps only settle, snooze and their undo (`:1476-1479`).
        guard !swipe(ctx).isEmpty, ctx.triageOnly else { return [] }
        return entries.filter { isTriage($0.action) || $0.isSnoozeMenu }
    }

    /// Exact port of RN `layoutThreadRowMenu` (`thread-row-menu-layout.ts:1-42`): on iOS (`nested: true`),
    /// when a row has more than 5 actions, keep the direct actions (`Copy thread`, `New thread on branch`,
    /// `Copy thread ID`, `Settle`/`Un-settle`/`Wake thread`, `Snooze`, `Pin`/`Unpin`) at top level and fold
    /// secondary items (with multi-item `Arrange` nested as its own submenu) under `More >` (`ellipsis.circle`).
    public static func layoutMenu(_ entries: [ThreadRowMenuEntry], nested: Bool = true, locale: Locale = GoatL10n.activeLocale) -> [ThreadRowMenuEntry] {
        guard nested, entries.count > 5 else { return entries }
        let direct = entries.filter(isDirectMenuEntry)
        let arrange = entries.filter(isArrangementMenuEntry)
        let secondary = entries.filter { !isDirectMenuEntry($0) && !isArrangementMenuEntry($0) }
        var more: [ThreadRowMenuEntry] = []
        if arrange.count > 1 {
            more.append(ThreadRowMenuEntry(GoatL10n.sourceText("Arrange", locale: locale), nil, image: "arrow.up.arrow.down", children: arrange))
        } else {
            more.append(contentsOf: arrange)
        }
        more.append(contentsOf: secondary)
        guard !more.isEmpty else { return direct }
        return direct + [ThreadRowMenuEntry(GoatL10n.sourceText("More", locale: locale), nil, image: "ellipsis.circle", children: more)]
    }

    private static func isDirectMenuEntry(_ entry: ThreadRowMenuEntry) -> Bool {
        if entry.isSnoozeMenu { return true }
        switch entry.action {
        case .copyThread?, .newThreadOnBranch?, .copyThreadID?,
             .settle?, .unsettle?, .unsnooze?, .pin?, .unpin?:
            return true
        default:
            return false
        }
    }

    private static func isArrangementMenuEntry(_ entry: ThreadRowMenuEntry) -> Bool {
        switch entry.action {
        case .arrange?, .moveUp?, .moveDown?:
            return true
        default:
            return false
        }
    }

    private static func fullMenu(_ ctx: ThreadRowActionContext) -> [ThreadRowMenuEntry] {
        // RN leads every row's menu with Copy thread, remote rows included (`thread-list-v2-items.tsx:1373-1374`).
        let copyThread = ThreadRowMenuEntry(ctx.localized("Copy thread"), .copyThread, image: "doc.on.doc")
        let copyID = ThreadRowMenuEntry(ctx.localized("Copy thread ID"), .copyThreadID, image: "doc.on.doc")
        if ctx.life.isRemote { return [copyThread] + remoteMenu(ctx) + forkEntries(ctx) + [copyID] + remoteRemoval(ctx) }
        var entries: [ThreadRowMenuEntry] = [copyThread]
        if ctx.canStopChild { entries.append(ThreadRowMenuEntry(ctx.localized("Stop"), .stop, image: "stop.fill", destructive: true)) }
        if ctx.life.branch != nil && ctx.canStartThreadOnBranch {
            entries.append(ThreadRowMenuEntry(ThreadOrganizeCopy.newThreadOnBranch(ctx.locale), .newThreadOnBranch, image: "square.and.pencil"))
        }
        entries += forkEntries(ctx)
        entries.append(copyID)
        let archive = ThreadRowMenuEntry(ctx.localized("Archive"), .archive, image: "archivebox")
        let delete = ctx.calls.contains(.delete)
            ? [ThreadRowMenuEntry(ctx.localized("Delete"), .delete, image: "trash", destructive: true)] : []
        let titles = titleEntries(ctx) + parentEntries(ctx) + groupEntries(ctx)
        let autoSettle = autoSettleEntries(ctx)
        if ctx.row.snoozed {
            let wake = ctx.calls.contains(.unsnooze)
                ? [ThreadRowMenuEntry(ctx.localized("Wake thread"), .unsnooze, image: "clock")] : []
            return entries + wake + titles + autoSettle + [archive] + delete
        }
        if !ctx.settlementSupported {
            return entries + [archive] + arrangement(ctx, includeMoves: true) + titles + delete
        }
        if ctx.canUnsettle {
            let unsettle = ctx.calls.contains(.unsettle)
                ? [ThreadRowMenuEntry(ctx.localized("Un-settle"), .unsettle, image: "arrow.uturn.backward")] : []
            return entries + unsettle + arrangement(ctx, includeMoves: false) + titles + autoSettle + [archive] + delete
        }
        let settle = ctx.calls.contains(.settle) ? [ThreadRowMenuEntry(ctx.localized("Settle"), .settle, image: "checkmark")] : []
        let snooze = ctx.snoozable
            ? [ThreadRowMenuEntry(ctx.localized("Snooze"), nil, image: "clock", children: snoozeEntries(ctx))] : []
        return entries + settle + snooze + arrangement(ctx, includeMoves: true) + titles + autoSettle + [archive] + delete
    }

    private static func forkEntries(_ ctx: ThreadRowActionContext) -> [ThreadRowMenuEntry] {
        guard ctx.canFork else { return [] }
        let title = GoatL10n.sourceText("Fork thread", ko: "스레드 포크", locale: ctx.locale)
        guard ctx.canForkIntoWorktree else { return [ThreadRowMenuEntry(title, .fork(newWorktree: false), image: "arrow.triangle.branch")] }
        return [ThreadRowMenuEntry(title, nil, image: "arrow.triangle.branch", children: [
            ThreadRowMenuEntry(title, .fork(newWorktree: false)),
            ThreadRowMenuEntry(GoatL10n.sourceText("Fork thread in new worktree", ko: "새 워크트리에 스레드 포크", locale: ctx.locale), .fork(newWorktree: true)),
        ])]
    }

    static func snoozeEntries(_ ctx: ThreadRowActionContext) -> [ThreadRowMenuEntry] {
        ThreadRowMenuEntry.snoozeChoices(ctx.presets) + [ThreadRowMenuEntry(ctx.localized("Custom…"), .customSnooze)]
    }

    private static func arrangement(_ ctx: ThreadRowActionContext, includeMoves: Bool) -> [ThreadRowMenuEntry] {
        var entries: [ThreadRowMenuEntry] = []
        let reorderSupported = ctx.row.pinned
            ? ctx.capabilities.contains(.pinReorder)
            : !ctx.workingShelfEnabled && ctx.capabilities.contains(.activeReorder)
        if reorderSupported && ctx.calls.contains(.move) {
            if ctx.canOpenArrangement {
                entries.append(ThreadRowMenuEntry(ThreadOrganizeCopy.arrange(ctx.locale), .arrange, image: "line.3.horizontal"))
            }
            if includeMoves {
                entries.append(ThreadRowMenuEntry(ctx.localized("Move up"), .moveUp, image: "arrow.up", disabled: !ctx.row.canMoveUp))
                entries.append(ThreadRowMenuEntry(ctx.localized("Move down"), .moveDown, image: "arrow.down",
                                                  disabled: !ctx.row.canMoveDown))
            }
        }
        if ctx.capabilities.contains(.pinning) {
            entries.append(ctx.thread.isPinned
                ? ThreadRowMenuEntry(ctx.localized("Unpin"), .unpin, image: "pin.slash")
                : ThreadRowMenuEntry(ctx.localized("Pin"), .pin, image: "pin"))
        }
        return entries
    }

    private static func titleEntries(_ ctx: ThreadRowActionContext) -> [ThreadRowMenuEntry] {
        var entries: [ThreadRowMenuEntry] = []
        if ctx.calls.contains(.rename) {
            entries.append(ThreadRowMenuEntry(ctx.localized("Rename"), .rename, image: "square.and.pencil"))
        }
        if ctx.capabilities.contains(.titleRegeneration) && ctx.calls.contains(.regenerateTitle) {
            entries.append(ThreadRowMenuEntry(ctx.localized("Regenerate title"), .regenerateTitle, image: "arrow.clockwise"))
        }
        if ctx.life.canMarkUnread && ctx.calls.contains(.markUnread) {
            entries.append(ThreadRowMenuEntry(ctx.localized("Mark unread"), .markUnread, image: "envelope.badge"))
        }
        if ctx.life.canTurnIntoProject && ctx.calls.contains(.turnIntoProject) {
            entries.append(ThreadRowMenuEntry(ctx.localized("Turn into project"), .turnIntoProject, image: "folder.badge.plus",
                                              disabled: ctx.life.turnIntoProjectBlocked))
        }
        return entries
    }

    private static func parentEntries(_ ctx: ThreadRowActionContext) -> [ThreadRowMenuEntry] {
        let toProject = ctx.canMoveToProject ? [ThreadRowMenuEntry(ThreadProjectMove.Copy.menu(ctx.locale), .moveToProject, image: "folder")] : []
        guard ctx.canSetParent else { return toProject }
        var entries = toProject + [ThreadRowMenuEntry(ThreadOrganizeCopy.moveUnder(ctx.locale), .moveUnderThread, image: "arrow.turn.down.right")]
        if ctx.hasDisplayParent {
            entries.append(ThreadRowMenuEntry(ThreadOrganizeCopy.moveToTopLevel(ctx.locale), .moveToTopLevel, image: "arrow.up.to.line"))
        }
        return entries
    }

    /// Web "Move to section" (`sectionMenu.ts`): the other groups, a new one, then leaving the group it is in.
    private static func groupEntries(_ ctx: ThreadRowActionContext) -> [ThreadRowMenuEntry] {
        // A thread another computer's group holds can leave it, even when its own computer keeps no groups.
        guard ctx.canCreateGroup || ctx.groups.contains(where: \.isMember) else { return [] }
        let others = ctx.groups.filter { !$0.isMember }.map { group in
            ThreadRowMenuEntry(group.title, .setGroupMembership(groupID: group.groupID, included: true))
        }
        let held = ctx.groups.filter(\.isMember).map { group in
            ThreadRowMenuEntry(ThreadOrganizeCopy.removeFromGroup(group.title, ctx.locale),
                               .setGroupMembership(groupID: group.groupID, included: false), image: "folder.badge.minus")
        }
        let new = !ctx.canCreateGroup ? [] : [
            ThreadRowMenuEntry(ThreadOrganizeCopy.newGroupWithThread(ctx.locale), .newGroupWithThread, image: "folder.badge.plus"),
        ]
        return [ThreadRowMenuEntry(ThreadOrganizeCopy.moveToGroup(ctx.locale), nil, image: "folder", children: others + new + held)]
    }

    private static func autoSettleEntries(_ ctx: ThreadRowActionContext) -> [ThreadRowMenuEntry] {
        guard ctx.capabilities.contains(.autoSettleOptOut) && ctx.calls.contains(.autoSettle) else { return [] }
        let enabled = !ctx.life.autoSettleDisabled
        return [ThreadRowMenuEntry(ctx.localized("Auto-settle behavior"), nil, image: "timer", children: [
            ThreadRowMenuEntry(ctx.localized("Follow settings"), .autoSettle(enabled: true), checked: enabled),
            ThreadRowMenuEntry(ctx.localized("Never"), .autoSettle(enabled: false), checked: !enabled),
        ])]
    }

    private static func remoteMenu(_ ctx: ThreadRowActionContext) -> [ThreadRowMenuEntry] {
        var entries: [ThreadRowMenuEntry] = []
        if ctx.canStopRemote {
            entries.append(ThreadRowMenuEntry(ctx.localized("Stop"), .stop, image: "stop.fill", destructive: true))
        }
        if ctx.canMarkRemoteRead {
            entries.append(ThreadRowMenuEntry(ctx.localized("Mark as read"), .markRead, image: "envelope.open"))
        }
        guard ctx.life.canOperate && ctx.capabilities.contains(.remoteThreadCommands) else { return entries }
        entries.append(ctx.thread.isPinned
            ? ThreadRowMenuEntry(ctx.localized("Unpin"), .unpin, image: "pin.slash")
            : ThreadRowMenuEntry(ctx.localized("Pin"), .pin, image: "pin"))
        if ctx.canUnsettle {
            if ctx.calls.contains(.unsettle) {
                entries.append(ThreadRowMenuEntry(ctx.localized("Un-settle"), .unsettle, image: "arrow.uturn.backward"))
            }
        } else if ctx.calls.contains(.settle) {
            entries.append(ThreadRowMenuEntry(ctx.localized("Settle"), .settle, image: "checkmark"))
        }
        if ctx.row.snoozed {
            if ctx.calls.contains(.unsnooze) {
                entries.append(ThreadRowMenuEntry(ctx.localized("Wake thread"), .unsnooze, image: "clock"))
            }
        } else if ctx.snoozable {
            entries.append(ThreadRowMenuEntry(ctx.localized("Snooze"), nil, image: "clock", children: snoozeEntries(ctx)))
        }
        if ctx.calls.contains(.rename) {
            entries.append(ThreadRowMenuEntry(ctx.localized("Rename"), .rename, image: "square.and.pencil"))
        }
        if ctx.capabilities.contains(.titleRegeneration) && ctx.calls.contains(.regenerateTitle) {
            entries.append(ThreadRowMenuEntry(ctx.localized("Regenerate title"), .regenerateTitle, image: "arrow.clockwise"))
        }
        if ctx.life.canMarkUnread && ctx.calls.contains(.markUnread) {
            entries.append(ThreadRowMenuEntry(ctx.localized("Mark unread"), .markUnread, image: "envelope.badge"))
        }
        return entries + parentEntries(ctx) + groupEntries(ctx) + autoSettleEntries(ctx)
    }

    /// Web keeps Archive and Delete on another machine's rows (`threadMenu.ts:72-76`), under their own host capability.
    private static func remoteRemoval(_ ctx: ThreadRowActionContext) -> [ThreadRowMenuEntry] {
        guard ctx.life.canOperate && ctx.capabilities.contains(.remoteDeleteArchive) else { return [] }
        let archive = ThreadRowMenuEntry(ctx.localized("Archive"), .archive, image: "archivebox")
        return ctx.calls.contains(.delete)
            ? [archive, ThreadRowMenuEntry(ctx.localized("Delete"), .delete, image: "trash", destructive: true)] : [archive]
    }
}
