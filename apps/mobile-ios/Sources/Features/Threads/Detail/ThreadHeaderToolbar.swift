import SwiftUI

/// How the thread header lays out on this device: the iPad's split view and Terminal menu, or the phone's
/// one-tap Terminal. Tests and headless renders set it; the screen otherwise derives it from the device.
private struct ThreadHeaderLayoutKey: EnvironmentKey {
    static let defaultValue: ThreadHeaderLayout? = nil
}

public extension EnvironmentValues {
    var threadHeaderLayout: ThreadHeaderLayout? {
        get { self[ThreadHeaderLayoutKey.self] }
        set { self[ThreadHeaderLayoutKey.self] = newValue }
    }
}

/// The thread screen's nav-bar items as system toolbar items (RN `unstable_headerRightItems`,
/// `ThreadGitControls.tsx:347-519`, `ThreadHeader.tsx:112-134`). UIKit's `rightBarButtonItems` lays out RN's
/// array right-to-left inside one shared glass capsule (`[ •••  >_  folder  branch ]` on phone), so SwiftUI's
/// left-to-right `ToolbarItemGroup` renders `visualTrailingItems(from:)` in one unified group.
struct ThreadHeaderToolbar: ToolbarContent {
    let items: [ThreadHeaderItem]
    let gitEntries: [ThreadMenuEntry]
    let terminalEntries: [ThreadMenuEntry]
    let threadActionEntries: [ThreadMenuEntry]
    /// RN tints header items with `--color-primary-text` (native-stack's iOS default `colors.primary`,
    /// `useMobileNavigationTheme.ts:16`): the palette's ink, never the app's blue focus tint.
    let tint: Color
    /// Split view's leading New task (`useThreadHeaderOptions.tsx:89-98`).
    let showsNewTask: Bool
    /// Explicit split-view flag (`layout.usesSplitView`) so iPad split-view drafts never fall into the phone capsule.
    let usesSplitView: Bool
    /// The window's width between its side safe areas: decides which items fit next to the title on a phone. The screen
    /// passes the same value to the title, so both are planned from one width.
    let usableWidth: CGFloat
    let onAction: (ThreadChromeAction) -> Void
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    init(
        items: [ThreadHeaderItem],
        gitEntries: [ThreadMenuEntry],
        terminalEntries: [ThreadMenuEntry],
        threadActionEntries: [ThreadMenuEntry],
        tint: Color,
        showsNewTask: Bool,
        usesSplitView: Bool = false,
        usableWidth: CGFloat = ThreadHeaderCompactBudget.assumedUsableWidth,
        onAction: @escaping (ThreadChromeAction) -> Void
    ) {
        self.items = items
        self.gitEntries = gitEntries
        self.terminalEntries = terminalEntries
        self.threadActionEntries = threadActionEntries
        self.tint = tint
        self.showsNewTask = showsNewTask
        self.usesSplitView = usesSplitView
        self.usableWidth = usableWidth
        self.onAction = onAction
    }

    /// Leading-to-trailing visual order matching RN's UIKit `rightBarButtonItems`:
    /// phone `[.threadActions, .terminalButton, .files, .git]` (`[ •••  >_  folder  branch ]`),
    /// split view `[.threadActions, .terminalMenu, .git, .files]`.
    static func visualTrailingItems(from items: [ThreadHeaderItem]) -> [ThreadHeaderItem] {
        Array(items.reversed())
    }

    /// SF Symbol names rendered in visual trailing order (used by tests to guarantee zero duplicate `ellipsis`).
    static func visualTrailingSymbols(from items: [ThreadHeaderItem]) -> [String] {
        visualTrailingItems(from: items).map { symbol(for: $0) }
    }

    /// On compact phone navigation bars (iOS 26 Liquid Glass), placing 4 separate items inside
    /// `ToolbarItemGroup(placement: .topBarTrailing)` alongside a `.topBarLeading` title causes UIKit's
    /// `UIBarButtonItemGroup` to overflow items 3 & 4 (`.files` and `.git`) into a duplicate system `•••`
    /// button (`[ •••  >_  ••• ]`). Bundling the compact trailing actions inside a single non-overflowing
    /// `ToolbarItem` keeps all 4 controls visible inside one unified glass capsule with zero duplicate `•••`.
    static func usesUnifiedCompactTrailingItem(usesSplitView: Bool, itemCount: Int) -> Bool {
        #if os(iOS)
        return !usesSplitView && itemCount > 0
        #else
        return false
        #endif
    }

    static func symbol(for item: ThreadHeaderItem) -> String {
        switch item {
        case .git:
            return "point.topleft.down.curvedto.point.bottomright.up"
        case .files:
            return "folder"
        case .terminalButton(let liveCount, _):
            return ThreadHeaderLogic.terminalSymbol(liveCount: liveCount)
        case .terminalMenu:
            return "terminal"
        case .sideChatFinish:
            return "checkmark"
        case .threadActions:
            return "ellipsis"
        }
    }

    /// Leading nav-bar placement.
    private static var leadingPlacement: ToolbarItemPlacement {
        #if os(iOS)
        .topBarLeading
        #else
        .navigation
        #endif
    }

    private static var placement: ToolbarItemPlacement {
        #if os(iOS)
        .topBarTrailing
        #else
        .primaryAction
        #endif
    }

    var body: some ToolbarContent {
        if showsNewTask {
            ToolbarItem(placement: Self.leadingPlacement) {
                Button {
                    onAction(.startNewTask)
                } label: {
                    Label(GoatL10n.sourceText("New task"), systemImage: "square.and.pencil")
                }
                .tint(tint)
                .accessibilityLabel(GoatL10n.sourceText("New task"))
                .accessibilityIdentifier("thread-left-new-task")
            }
        }
        let trailingItems = Self.visualTrailingItems(from: items)
        if Self.usesUnifiedCompactTrailingItem(usesSplitView: usesSplitView, itemCount: trailingItems.count) {
            ToolbarItem(placement: Self.placement) {
                let isSideChatBar = trailingItems.contains(.sideChatFinish)
                let showLabeledFinish = ThreadSideChatHeaderBudget.showsLabeledFinish(
                    usableWidth: usableWidth, isAccessibilitySize: dynamicTypeSize.isAccessibilitySize
                )
                let fold = isSideChatBar
                    ? ThreadHeaderCompactBudget.Fold(visible: trailingItems, overflow: [])
                    : ThreadHeaderCompactBudget.fold(visualItems: trailingItems, usableWidth: usableWidth)
                HStack(spacing: ThreadHeaderCompactBudget.slotSpacing) {
                    ForEach(fold.visible) { item in
                        if item == .sideChatFinish {
                            let copy = ThreadSideChatCopy(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
                            ThreadSideChatFinishButton(
                                showLabel: showLabeledFinish,
                                tint: tint,
                                label: copy.finishShort,
                                accessibilityLabelText: copy.finishAccessibility
                            ) { onAction(.archiveSideChat) }
                        } else {
                            // A Menu takes 38 pt for a 34 pt label, so each slot sets the width the budget counts.
                            compactItemView(item, overflow: fold.overflow)
                                .frame(width: ThreadHeaderCompactBudget.slotWidth)
                        }
                    }
                }
                .padding(.horizontal, ThreadHeaderCompactBudget.clusterPadding)
                .fixedSize()
            }
        } else {
            ToolbarItemGroup(placement: Self.placement) {
                let fold = ThreadHeaderCompactBudget.fold(visualItems: trailingItems, usableWidth: usableWidth)
                ForEach(fold.visible) { item in
                    itemView(item, overflow: fold.overflow)
                        .tint(tint)
                }
            }
        }
    }

    @ViewBuilder
    private func compactItemView(_ item: ThreadHeaderItem, overflow: [ThreadHeaderItem]) -> some View {
        switch item {
        case .git:
            Menu {
                ThreadMenuEntriesView(title: GoatL10n.sourceText("Git"), entries: gitEntries, onAction: onAction)
            } label: {
                compactIcon(Self.symbol(for: item), disabled: false)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(GoatL10n.sourceText("Git actions"))
            .accessibilityIdentifier(item.id)
        case .files(let disabled):
            Button {
                onAction(.openFiles)
            } label: {
                compactIcon(Self.symbol(for: item), disabled: disabled)
            }
            .buttonStyle(.plain)
            .disabled(disabled)
            .accessibilityLabel(GoatL10n.sourceText("Open files"))
            .accessibilityIdentifier(item.id)
        case .terminalButton(let liveCount, let disabled):
            Button {
                onAction(.openTerminal(terminalID: nil))
            } label: {
                compactIcon(Self.symbol(for: item), disabled: disabled)
            }
            .buttonStyle(.plain)
            .disabled(disabled)
            .accessibilityLabel(ThreadHeaderLogic.terminalButtonLabel(liveCount: liveCount))
            .accessibilityIdentifier(item.id)
        case .terminalMenu(let disabled):
            Menu {
                ThreadMenuEntriesView(title: GoatL10n.sourceText("Terminal"), entries: terminalEntries, onAction: onAction)
            } label: {
                compactIcon(Self.symbol(for: item), disabled: disabled)
            }
            .buttonStyle(.plain)
            .disabled(disabled)
            .accessibilityLabel(GoatL10n.sourceText("Open terminal"))
            .accessibilityIdentifier(item.id)
        case .sideChatFinish:
            let copy = ThreadSideChatCopy(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
            Button { onAction(.archiveSideChat) } label: {
                compactIcon(Self.symbol(for: item), disabled: false)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(copy.finishAccessibility)
            .accessibilityIdentifier(item.id)
        case .threadActions:
            Menu {
                threadActionsMenu(overflow)
            } label: {
                compactIcon(Self.symbol(for: item), disabled: false)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(threadActionEntries.isEmpty ? GoatL10n.sourceText("More actions") : GoatL10n.sourceText("Thread actions"))
            .accessibilityIdentifier(item.id)
        }
    }

    @ViewBuilder
    private func threadActionsMenu(_ overflow: [ThreadHeaderItem]) -> some View {
        // The items that are not in the bar come first, as on Android (headerMenu.android.ts:159-254).
        let folded = ThreadHeaderCompactBudget.overflowEntries(
            overflow, gitEntries: gitEntries, terminalEntries: terminalEntries
        )
        if !folded.isEmpty {
            ThreadMenuEntriesView(title: nil, entries: folded, onAction: onAction)
        }
        if !threadActionEntries.isEmpty {
            ThreadMenuEntriesView(title: GoatL10n.sourceText("Thread actions"), entries: threadActionEntries, onAction: onAction)
        }
    }

    private func compactIcon(_ symbolName: String, disabled: Bool) -> some View {
        Image(systemName: symbolName)
            .font(.system(size: 15.5, weight: .medium))
            .foregroundStyle(disabled ? tint.opacity(0.35) : tint)
            .frame(width: ThreadHeaderCompactBudget.slotWidth, height: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
    }

    @ViewBuilder
    private func itemView(_ item: ThreadHeaderItem, overflow: [ThreadHeaderItem]) -> some View {
        switch item {
        case .git:
            Menu {
                ThreadMenuEntriesView(title: GoatL10n.sourceText("Git"), entries: gitEntries, onAction: onAction)
            } label: {
                Label(GoatL10n.sourceText("Git"), systemImage: "point.topleft.down.curvedto.point.bottomright.up")
            }
            .accessibilityLabel(GoatL10n.sourceText("Git actions"))
            .accessibilityIdentifier(item.id)
        case .files(let disabled):
            Button {
                onAction(.openFiles)
            } label: {
                Label(GoatL10n.sourceText("Files"), systemImage: "folder")
            }
            .disabled(disabled)
            .accessibilityLabel(GoatL10n.sourceText("Open files"))
            .accessibilityIdentifier(item.id)
        case .terminalButton(let liveCount, let disabled):
            Button {
                onAction(.openTerminal(terminalID: nil))
            } label: {
                Label(GoatL10n.sourceText("Terminal"), systemImage: ThreadHeaderLogic.terminalSymbol(liveCount: liveCount))
            }
            .disabled(disabled)
            .accessibilityLabel(ThreadHeaderLogic.terminalButtonLabel(liveCount: liveCount))
            .accessibilityIdentifier(item.id)
        case .terminalMenu(let disabled):
            Menu {
                ThreadMenuEntriesView(title: GoatL10n.sourceText("Terminal"), entries: terminalEntries, onAction: onAction)
            } label: {
                Label(GoatL10n.sourceText("Terminal"), systemImage: "terminal")
            }
            .disabled(disabled)
            .accessibilityLabel(GoatL10n.sourceText("Open terminal"))
            .accessibilityIdentifier(item.id)
        case .sideChatFinish:
            let copy = ThreadSideChatCopy(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
            Button {
                onAction(.archiveSideChat)
            } label: {
                Label(copy.finishShort, systemImage: "checkmark")
            }
            .accessibilityLabel(copy.finishAccessibility)
            .accessibilityIdentifier(item.id)
        case .threadActions:
            Menu {
                threadActionsMenu(overflow)
            } label: {
                Label(GoatL10n.sourceText("Thread actions"), systemImage: "ellipsis")
            }
            .accessibilityLabel(GoatL10n.sourceText("Thread actions"))
            .accessibilityIdentifier(item.id)
        }
    }
}

/// A header menu's rows: title, the quiet description line iOS menus show under it, and the SF Symbol.
struct ThreadMenuEntriesView: View {
    /// Nil lists the rows without a section heading.
    let title: String?
    let entries: [ThreadMenuEntry]
    let onAction: (ThreadChromeAction) -> Void

    var body: some View {
        if let title {
            Section(title) { rows }
        } else {
            rows
        }
    }

    private var rows: some View {
        ForEach(entries) { entry in
            row(entry)
        }
    }

    @ViewBuilder
    private func row(_ entry: ThreadMenuEntry) -> some View {
        if let children = entry.children {
            Menu {
                ForEach(children) { child in
                    button(child)
                }
            } label: {
                rowLabel(entry)
            }
            .disabled(entry.disabled)
        } else {
            button(entry)
        }
    }

    private func button(_ entry: ThreadMenuEntry) -> some View {
        Button(role: entry.destructive ? .destructive : nil) {
            onAction(entry.action)
        } label: {
            rowLabel(entry)
        }
        .disabled(entry.disabled)
    }

    /// iOS menus read the first `Text` as the row title and the second as its description line.
    /// Text-only entries (such as RN `Thread actions` items) omit `Label`'s icon slot cleanly.
    @ViewBuilder
    private func rowLabel(_ entry: ThreadMenuEntry) -> some View {
        if let symbol = entry.symbol {
            Label {
                Text(entry.title)
                if let subtitle = entry.subtitle {
                    Text(subtitle)
                }
            } icon: {
                Image(systemName: symbol)
            }
        } else {
            Text(entry.title)
            if let subtitle = entry.subtitle {
                Text(subtitle)
            }
        }
    }
}

extension ThreadHeaderLayout {
    /// The compact title's width: what the Back button, the margins and the trailing cluster as drawn leave
    /// (`ThreadHeaderCompactBudget`). Items that would leave the title under its minimum are in the ••• menu.
    static func titleWidth(usableWidth: CGFloat, actions: Int) -> CGFloat {
        ThreadHeaderCompactBudget.titleWidth(usableWidth: usableWidth, actions: actions)
    }
}

/// The phone header's widths as iOS 27 lays them out: the system Back button, the bar's margins, the gaps around the title,
/// and the trailing cluster of 34 pt items 2 pt apart inside Liquid Glass. If the plan is even a few points too wide, iOS
/// replaces the whole cluster with its own "More" button, so ThreadHeaderRenderedBarTests checks it in a real bar. Like Android (`splitThreadHeaderPillActions`), items fold into the ••• menu, Git first,
/// once the title would be narrower than `minTitleWidth`.
enum ThreadHeaderCompactBudget {
    static let backButton: CGFloat = 44
    /// 12 pt from Back to the title, and 12 pt from the title to the cluster.
    static let groupGaps: CGFloat = 24
    static let slotWidth: CGFloat = 34
    static let slotSpacing: CGFloat = 2
    static let clusterPadding: CGFloat = 2
    /// The Liquid Glass capsule's inset on each side of the cluster.
    static let glassInset: CGFloat = 4
    /// Room for the bar's rounding.
    static let slack: CGFloat = 2
    static let minTitleWidth: CGFloat = 116
    static let maxTitleWidth: CGFloat = 240
    /// A header shows at most two trailing controls, the ••• menu included (MOB-CRAFT-07).
    static let maxSlots = 2
    /// Used only where no window can be read yet.
    static let assumedUsableWidth: CGFloat = 390

    /// The bar's two side margins: 16 pt each, 20 pt on the large phones.
    static func outerMargins(usableWidth: CGFloat) -> CGFloat { usableWidth >= 414 ? 40 : 32 }

    static func clusterWidth(slots: Int) -> CGFloat {
        guard slots > 0 else { return 0 }
        return CGFloat(slots) * slotWidth + CGFloat(slots - 1) * slotSpacing + 2 * (clusterPadding + glassInset)
    }

    private static func room(_ usableWidth: CGFloat) -> CGFloat {
        usableWidth - backButton - outerMargins(usableWidth: usableWidth) - groupGaps - slack
    }

    /// How many items the bar shows: at most `maxSlots`, and fewer when the title would be under its minimum.
    static func visibleSlots(usableWidth: CGFloat, actions: Int) -> Int {
        guard actions > 0 else { return 0 }
        var slots = min(actions, maxSlots)
        while slots > 1, room(usableWidth) - clusterWidth(slots: slots) < minTitleWidth { slots -= 1 }
        return slots
    }

    static func titleWidth(usableWidth: CGFloat, actions: Int) -> CGFloat {
        let slots = visibleSlots(usableWidth: usableWidth, actions: actions)
        return min(maxTitleWidth, max(36, room(usableWidth) - clusterWidth(slots: slots)))
    }

    struct Fold: Equatable {
        /// Leading to trailing, the ••• menu first when anything folded.
        let visible: [ThreadHeaderItem]
        /// What moved into the ••• menu, in the bar's order.
        let overflow: [ThreadHeaderItem]
    }

    /// Splits the bar's items (leading-to-trailing, `[•••, >_, folder, branch]`) for this width. Items fold from the
    /// trailing end; a ••• menu is added when the row had none.
    static func fold(visualItems: [ThreadHeaderItem], usableWidth: CGFloat) -> Fold {
        let slots = visibleSlots(usableWidth: usableWidth, actions: visualItems.count)
        guard slots < visualItems.count else { return Fold(visible: visualItems, overflow: []) }
        let direct = visualItems.filter { $0 != .threadActions }
        let kept = Array(direct.prefix(max(0, slots - 1)))
        return Fold(visible: [.threadActions] + kept, overflow: Array(direct.dropFirst(kept.count)))
    }

    /// The ••• menu rows of folded items: each opens what its button or menu did.
    static func overflowEntries(
        _ overflow: [ThreadHeaderItem], gitEntries: [ThreadMenuEntry], terminalEntries: [ThreadMenuEntry]
    ) -> [ThreadMenuEntry] {
        overflow.compactMap { item in
            switch item {
            case .git:
                return gitEntries.isEmpty ? nil : ThreadMenuEntry(
                    id: "overflow-git", title: GoatL10n.sourceText("Git"), symbol: "point.topleft.down.curvedto.point.bottomright.up",
                    children: gitEntries, action: .none
                )
            case .files(let disabled):
                return ThreadMenuEntry(id: "overflow-files", title: GoatL10n.sourceText("Open files"), symbol: "folder",
                                       disabled: disabled, action: .openFiles)
            case .terminalButton(let liveCount, let disabled):
                return ThreadMenuEntry(id: "overflow-terminal", title: ThreadHeaderLogic.terminalButtonLabel(liveCount: liveCount),
                                       symbol: ThreadHeaderLogic.terminalSymbol(liveCount: liveCount), disabled: disabled, action: .openTerminal(terminalID: nil))
            case .terminalMenu(let disabled):
                return ThreadMenuEntry(id: "overflow-terminal", title: GoatL10n.sourceText("Terminal"), symbol: "terminal",
                                       disabled: disabled, children: terminalEntries, action: .none)
            case .sideChatFinish:
                return nil
            case .threadActions:
                return nil
            }
        }
    }
}

struct ThreadCompactTitle: View {
    let title: String
    let subtitle: String?
    let width: CGFloat
    var autoReviewActive: Bool = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 6) {
                Text(title).font(.headline.weight(.semibold))
                if autoReviewActive {
                    ThreadAutoReviewBadgeView(active: true)
                }
            }
            if let subtitle, !subtitle.isEmpty {
                Text(subtitle).font(.caption).foregroundStyle(.secondary)
            }
        }
        .lineLimit(1)
        .frame(width: width, alignment: .leading)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
        .allowsHitTesting(false)
    }
}
