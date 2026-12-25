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
    let onAction: (ThreadChromeAction) -> Void

    init(
        items: [ThreadHeaderItem],
        gitEntries: [ThreadMenuEntry],
        terminalEntries: [ThreadMenuEntry],
        threadActionEntries: [ThreadMenuEntry],
        tint: Color,
        showsNewTask: Bool,
        usesSplitView: Bool = false,
        onAction: @escaping (ThreadChromeAction) -> Void
    ) {
        self.items = items
        self.gitEntries = gitEntries
        self.terminalEntries = terminalEntries
        self.threadActionEntries = threadActionEntries
        self.tint = tint
        self.showsNewTask = showsNewTask
        self.usesSplitView = usesSplitView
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
                HStack(spacing: 2) {
                    ForEach(trailingItems) { item in
                        compactItemView(item)
                    }
                }
                .padding(.horizontal, 2)
                .fixedSize()
            }
        } else {
            ToolbarItemGroup(placement: Self.placement) {
                ForEach(trailingItems) { item in
                    itemView(item)
                        .tint(tint)
                }
            }
        }
    }

    @ViewBuilder
    private func compactItemView(_ item: ThreadHeaderItem) -> some View {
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
        case .threadActions:
            Menu {
                ThreadMenuEntriesView(title: GoatL10n.sourceText("Thread actions"), entries: threadActionEntries, onAction: onAction)
            } label: {
                compactIcon(Self.symbol(for: item), disabled: false)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(GoatL10n.sourceText("Thread actions"))
            .accessibilityIdentifier(item.id)
        }
    }

    private func compactIcon(_ symbolName: String, disabled: Bool) -> some View {
        Image(systemName: symbolName)
            .font(.system(size: 15.5, weight: .medium))
            .foregroundStyle(disabled ? tint.opacity(0.35) : tint)
            .frame(width: 34, height: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
    }

    @ViewBuilder
    private func itemView(_ item: ThreadHeaderItem) -> some View {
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
        case .threadActions:
            Menu {
                ThreadMenuEntriesView(title: GoatL10n.sourceText("Thread actions"), entries: threadActionEntries, onAction: onAction)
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
    let title: String
    let entries: [ThreadMenuEntry]
    let onAction: (ThreadChromeAction) -> Void

    var body: some View {
        Section(title) {
            ForEach(entries) { entry in
                row(entry)
            }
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
    /// Reserve the native Back button, outer margins, inter-group gaps and each trailing hit target.
    static func titleWidth(usableWidth: CGFloat, actions: Int) -> CGFloat {
        let room = usableWidth - 100 - CGFloat(actions) * 56
        return min(240, max(36, room))
    }
}

struct ThreadCompactTitle: View {
    let title: String
    let subtitle: String?
    let width: CGFloat

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(title).font(.headline.bold())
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
