import SwiftUI

/// Row status word (`PHIL-02`): idle is silent, running and failed stay neutral ink, only Needs you is attention.
public struct ThreadRowStatusPresentation: Sendable, Equatable {
    public enum Tone: Sendable, Equatable {
        case neutral
        case attention
    }

    public let label: String
    public let tone: Tone

    public init(label: String, tone: Tone) {
        self.label = label
        self.tone = tone
    }

    public static func presentation(for runState: ThreadRunState) -> ThreadRowStatusPresentation? {
        switch runState {
        case .idle: return nil
        case .running: return ThreadRowStatusPresentation(label: "Running", tone: .neutral)
        case .needsApproval: return ThreadRowStatusPresentation(label: "Needs you", tone: .attention)
        case .failed: return ThreadRowStatusPresentation(label: "Failed", tone: .neutral)
        }
    }
}

/// RN `ThreadListV2Row`: a card row (title, status or time, origin line) or a slim settled/snoozed row,
/// with RN's left swipe (`swipeActions`) and long-press menu (`contextMenu`).
struct ThreadRowView: View {
    @Environment(\.goatPalette) private var palette
    let row: ThreadListRowModel
    let swipe: ThreadRowSwipe
    let menu: [ThreadRowMenuEntry]
    let showsPreview: Bool
    let snoozeWakeLabel: String?
    let onOpen: () -> Void
    let onAction: (ThreadRowAction) -> Void

    private var thread: ThreadSummary { row.thread }
    private var isSlim: Bool { row.variant == .slim }

    var body: some View {
        Button(action: onOpen) {
            VStack(alignment: .leading, spacing: isSlim ? 0 : 4) {
                titleLine
                if !isSlim {
                    Text(originLine)
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .padding(.leading, 22)
                    if showsPreview && !thread.previewText.isEmpty {
                        Text(thread.previewText)
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                            .padding(.leading, 22)
                    }
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.vertical, isSlim ? 9 : 11)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(accessibilityLabel)
        .accessibilityHint(accessibilityHint)
        .contextMenu { ThreadRowMenuContent(entries: menu, onAction: onAction) }
        .swipeActions(edge: .trailing, allowsFullSwipe: swipe.primary != nil) {
            if let primary = swipe.primary {
                Button(role: primary.destructive ? .destructive : nil) {
                    onAction(primary.action)
                } label: {
                    Label(primary.label, systemImage: primary.systemImage)
                }
                .tint(primary.destructive ? palette.danger.color : Self.swipeTint(palette, primary: true))
                .accessibilityLabel(primary.accessibilityLabel)
            }
            if let snooze = swipe.snooze {
                Menu {
                    Section("Snooze until") { ThreadRowMenuContent(entries: snooze, onAction: onAction) }
                } label: {
                    Label("Snooze", systemImage: "clock")
                }
                .tint(Self.swipeTint(palette, primary: false))
                .accessibilityLabel("Choose when to snooze \(thread.title)")
            }
        }
    }

    /// System swipe labels are always white, so Dark uses the dark grey surfaces instead of RN's light
    /// primary circle with dark ink (listed under native look deviations).
    static func swipeTint(_ palette: GoatColorPalette, primary: Bool) -> Color {
        if RNWorkspaceSurfaces.isDark(palette) {
            return primary ? palette.border.color : palette.groupedCard.color
        }
        return primary ? palette.primary.color : palette.foregroundMuted.color
    }

    private var titleLine: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            leadingMark
            Text(thread.title)
                .font(isSlim ? .subheadline : .body)
                .fontWeight(isUnread ? .semibold : (isSlim ? .regular : .medium))
                .foregroundStyle(isSlim ? palette.foregroundMuted.color : palette.foreground.color)
                .lineLimit(1)
                .layoutPriority(1)
            Spacer(minLength: 8)
            trailing
                .fixedSize(horizontal: true, vertical: false)
        }
    }

    @ViewBuilder
    private var trailing: some View {
        HStack(spacing: 6) {
            if row.pinned {
                Image(systemName: "pin")
                    .font(.caption)
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityLabel("Pinned")
            }
            if row.snoozed, let snoozeWakeLabel {
                Text(snoozeWakeLabel)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            } else if !isSlim, let status = ThreadRowStatusPresentation.presentation(for: thread.runState) {
                Text(status.label)
                    .font(.footnote.weight(.bold))
                    .foregroundStyle(status.tone == .attention ? palette.attention.color
                        : (thread.runState == .failed ? palette.foregroundMuted.color : palette.foreground.color))
            } else {
                Text(thread.updatedRelativeLabel)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
        }
    }

    @ViewBuilder
    private var leadingMark: some View {
        if thread.isOwnedAgent {
            GoatBotGlyphView(size: 14, inkColor: palette.iconMuted.color, eyeColor: palette.screen.color)
        } else {
            Image(systemName: "person.2")
                .font(.caption2.weight(.medium))
                .foregroundStyle(palette.iconMuted.color)
                .frame(width: 14, height: 14)
                .accessibilityHidden(true)
        }
    }

    private var isUnread: Bool { thread.unreadCount > 0 }

    private var originLine: String {
        var parts = [thread.projectName, thread.machineName].filter { !$0.isEmpty }
        if let remote = row.lifecycle.remoteMachineName, !parts.contains(remote) { parts.append(remote) }
        return parts.joined(separator: " · ")
    }

    private var accessibilityLabel: String {
        var parts = [thread.title, thread.projectName, thread.machineName]
        if let status = ThreadRowStatusPresentation.presentation(for: thread.runState) { parts.append(status.label) }
        if row.pinned { parts.append("Pinned") }
        if isUnread { parts.append("Unread") }
        parts.append(row.snoozed ? (snoozeWakeLabel ?? thread.updatedRelativeLabel) : thread.updatedRelativeLabel)
        return parts.filter { !$0.isEmpty }.joined(separator: ", ")
    }

    /// RN `swipeAccessibilityHint` (`thread-list-v2-items.tsx:970-977`).
    private var accessibilityHint: String {
        guard let primary = swipe.primary else {
            return swipe.snooze == nil ? "Opens the thread" : "Opens the thread. Swipe left for snooze actions."
        }
        let action = primary.label.lowercased()
        return swipe.snooze == nil
            ? "Opens the thread. Swipe left to \(action)."
            : "Opens the thread. Swipe left for \(action) and snooze actions."
    }
}

/// Renders `ThreadRowMenuEntry` lists as native menu buttons and submenus.
struct ThreadRowMenuContent: View {
    let entries: [ThreadRowMenuEntry]
    let onAction: (ThreadRowAction) -> Void

    var body: some View {
        ForEach(entries) { entry in
            if entry.children.isEmpty {
                button(entry)
            } else {
                Menu {
                    ForEach(entry.children) { button($0) }
                } label: {
                    if let image = entry.systemImage { Label(entry.title, systemImage: image) } else { Text(entry.title) }
                }
            }
        }
    }

    @ViewBuilder
    private func button(_ entry: ThreadRowMenuEntry) -> some View {
        Button(role: entry.destructive ? .destructive : nil) {
            if let action = entry.action { onAction(action) }
        } label: {
            if entry.checked {
                Label(entry.title, systemImage: "checkmark")
            } else if let subtitle = entry.subtitle {
                Text(entry.title)
                Text(subtitle)
            } else if let image = entry.systemImage {
                Label(entry.title, systemImage: image)
            } else {
                Text(entry.title)
            }
        }
        .disabled(entry.disabled)
    }
}
