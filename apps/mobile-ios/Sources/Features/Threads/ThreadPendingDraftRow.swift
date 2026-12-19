import SwiftUI

/// Testable presentation model for `ThreadPendingDraftRow` (RN `ThreadListV2PendingRow`,
/// `thread-list-v2-items.tsx:176-274, 345-347`).
struct ThreadPendingDraftRowPresentation: Equatable, Sendable {
    let projectIconSymbol: String?
    let projectTitle: String?
    let branch: String?
    let machineLabel: String?
    let machineSymbol: String?
    let showTrailingDivider: Bool

    var showsMetaLine: Bool {
        projectIconSymbol != nil
            || !(projectTitle ?? "").isEmpty
            || !(branch ?? "").isEmpty
            || !(machineLabel ?? "").isEmpty
    }

    static func resolve(
        draft: NewTaskPendingDraft,
        hasProject: Bool,
        projectTitle: String?,
        fallbackBranch: String? = nil,
        machineLabel: String?,
        machineKind: NewTaskEnvironmentOption.Kind? = nil,
        showTrailingDivider: Bool = false
    ) -> Self {
        _ = (hasProject, fallbackBranch, machineKind)
        return Self(
            projectIconSymbol: nil,
            projectTitle: projectTitle,
            branch: draft.branch,
            machineLabel: machineLabel,
            machineSymbol: nil,
            showTrailingDivider: false
        )
    }
}

/// RN `ThreadListV2PendingRow` (`thread-list-v2-items.tsx:128-356`): title with the model's status tag,
/// then project · branch · machine, and Retry when an upload failed. Tap opens the draft or pending thread;
/// swipe and the long-press menu offer Discard (drafts) or Delete (queued creations).
struct ThreadPendingDraftRow: View {
    @Environment(\.goatPalette) private var palette
    let draft: NewTaskPendingDraft
    let projectTitle: String?
    /// RN shows the machine only when more than one environment is saved.
    let machineLabel: String?
    let onOpen: () -> Void
    let onDiscard: () -> Void
    var onRetryUpload: (() -> Void)? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text(draft.title)
                    .font(.body.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if draft.state == .draft {
                    HStack(spacing: 4) {
                        Image(systemName: "square.and.pencil")
                            .font(.system(size: 10))
                        Text(draft.statusLabel)
                            .font(.caption)
                    }
                    .foregroundStyle(palette.warning.color)
                    .accessibilityHidden(true)
                } else {
                    Text(draft.statusLabel)
                        .font(.caption)
                        .foregroundStyle(palette.iconMuted.color)
                        .lineLimit(1)
                        .accessibilityHidden(true)
                }
            }
            if let meta {
                meta
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            if draft.canRetryUpload, let onRetryUpload {
                Button(action: onRetryUpload) {
                    Text("Retry")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.primary.color)
                        .padding(.horizontal, 10)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.borderless)
                .accessibilityLabel("Retry upload")
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 11)
        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
        .contentShape(Rectangle())
        .onTapGesture(perform: onOpen)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilityLabel)
        .accessibilityAddTraits(.isButton)
        .accessibilityAction(.default) { onOpen() }
        .modifier(RetryUploadAccessibilityAction(enabled: draft.canRetryUpload && onRetryUpload != nil, onRetry: { onRetryUpload?() }))
        .modifier(PendingRowRemoveActions(
            actionLabel: draft.destructiveActionLabel,
            title: draft.title,
            tint: palette.danger.color,
            onRemove: onDiscard
        ))
    }

    private var meta: Text? {
        var parts: [Text] = []
        if let projectTitle, !projectTitle.isEmpty { parts.append(Text(projectTitle)) }
        if let branch = draft.branch, !branch.isEmpty { parts.append(Text(branch).font(.caption.monospaced())) }
        if let machineLabel, !machineLabel.isEmpty {
            parts.append(Text(machineLabel).foregroundStyle(palette.iconMuted.color))
        }
        guard var line = parts.first else { return nil }
        for part in parts.dropFirst() { line = line + Text(" · ") + part }
        return line
    }

    private var accessibilityLabel: String {
        Self.accessibilityLabel(draft: draft, projectTitle: projectTitle, machineLabel: machineLabel)
    }

    static func accessibilityLabel(draft: NewTaskPendingDraft, projectTitle: String?, machineLabel: String?) -> String {
        ["\(draft.title), \(draft.statusLabel.lowercased())", projectTitle, draft.branch, machineLabel]
            .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ", ")
    }
}

private struct RetryUploadAccessibilityAction: ViewModifier {
    let enabled: Bool
    let onRetry: () -> Void

    func body(content: Content) -> some View {
        if enabled {
            content.accessibilityAction(named: Text("Retry upload"), onRetry)
        } else {
            content
        }
    }
}

/// Discard or Delete from the swipe, the long-press menu and VoiceOver, only where the row allows it.
private struct PendingRowRemoveActions: ViewModifier {
    let actionLabel: String?
    let title: String
    let tint: Color
    let onRemove: () -> Void

    func body(content: Content) -> some View {
        if let actionLabel {
            content
                .accessibilityAction(named: Text(actionLabel)) { onRemove() }
                .contextMenu {
                    Button(role: .destructive, action: onRemove) { Label(actionLabel, systemImage: "trash") }
                }
                .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                    Button(role: .destructive, action: onRemove) { Label(actionLabel, systemImage: "trash") }
                        .tint(tint)
                        .accessibilityLabel("\(actionLabel) \(title)")
                }
        } else {
            content
        }
    }
}
