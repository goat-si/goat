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
/// `ThreadGitControls.tsx:347-519`, `ThreadHeader.tsx:112-134`). On iOS 26 they take the system glass; Git,
/// Files and Terminal share one background and Thread actions sits apart, as RN's `sharesBackground` does.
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
    let onAction: (ThreadChromeAction) -> Void

    /// Trailing nav-bar items, laid out leading to trailing in declaration order (RN's visual order).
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

    private var sharedItems: [ThreadHeaderItem] {
        items.filter { $0 != .threadActions }
    }

    var body: some ToolbarContent {
        if showsNewTask {
            ToolbarItem(placement: Self.leadingPlacement) {
                Button {
                    onAction(.startNewTask)
                } label: {
                    Label("New task", systemImage: "square.and.pencil")
                }
                .tint(tint)
                .accessibilityLabel("New task")
                .accessibilityIdentifier("thread-left-new-task")
            }
        }
        ToolbarItemGroup(placement: Self.placement) {
            ForEach(sharedItems) { item in
                itemView(item)
                    .tint(tint)
            }
        }
        if items.contains(.threadActions) {
            ToolbarItem(placement: Self.placement) {
                Menu {
                    ThreadMenuEntriesView(title: "Thread actions", entries: threadActionEntries, onAction: onAction)
                } label: {
                    Label("Thread actions", systemImage: "ellipsis")
                }
                .tint(tint)
                .accessibilityLabel("Thread actions")
                .accessibilityIdentifier("thread-actions")
            }
        }
    }

    @ViewBuilder
    private func itemView(_ item: ThreadHeaderItem) -> some View {
        switch item {
        case .git:
            Menu {
                ThreadMenuEntriesView(title: "Git", entries: gitEntries, onAction: onAction)
            } label: {
                Label("Git", systemImage: "point.topleft.down.curvedto.point.bottomright.up")
            }
            .accessibilityLabel("Git actions")
            .accessibilityIdentifier(item.id)
        case .files(let disabled):
            Button {
                onAction(.openFiles)
            } label: {
                Label("Files", systemImage: "folder")
            }
            .disabled(disabled)
            .accessibilityLabel("Open files")
            .accessibilityIdentifier(item.id)
        case .terminalButton(let liveCount, let disabled):
            Button {
                onAction(.openTerminal(terminalID: nil))
            } label: {
                Label("Terminal", systemImage: ThreadHeaderLogic.terminalSymbol(liveCount: liveCount))
            }
            .disabled(disabled)
            .accessibilityLabel(ThreadHeaderLogic.terminalButtonLabel(liveCount: liveCount))
            .accessibilityIdentifier(item.id)
        case .terminalMenu(let disabled):
            Menu {
                ThreadMenuEntriesView(title: "Terminal", entries: terminalEntries, onAction: onAction)
            } label: {
                Label("Terminal", systemImage: "terminal")
            }
            .disabled(disabled)
            .accessibilityLabel("Open terminal")
            .accessibilityIdentifier(item.id)
        case .threadActions:
            EmptyView()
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
    private func rowLabel(_ entry: ThreadMenuEntry) -> some View {
        Label {
            Text(entry.title)
            if let subtitle = entry.subtitle {
                Text(subtitle)
            }
        } icon: {
            if let symbol = entry.symbol {
                Image(systemName: symbol)
            }
        }
    }
}
