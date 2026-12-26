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
        let trimmedTitle = projectTitle?.trimmingCharacters(in: .whitespacesAndNewlines)
        let title = (trimmedTitle?.isEmpty == false) ? trimmedTitle : nil
        let projectIconSymbol = (hasProject || title != nil) ? "folder.fill" : nil
        let branch = NewTaskPendingDrafts.resolvedBranch(for: draft, fallbackBranch: fallbackBranch)
        let trimmedMachine = machineLabel?.trimmingCharacters(in: .whitespacesAndNewlines)
        let machine = (trimmedMachine?.isEmpty == false) ? trimmedMachine : nil
        let machineSymbol: String? = if machine != nil, let machineKind {
            NewTaskEnvironmentPickerModel.symbolName(for: machineKind)
        } else {
            nil
        }
        return Self(
            projectIconSymbol: projectIconSymbol,
            projectTitle: title,
            branch: branch,
            machineLabel: machine,
            machineSymbol: machineSymbol,
            showTrailingDivider: showTrailingDivider
        )
    }
}

/// RN `ThreadListV2PendingRow` (`thread-list-v2-items.tsx:128-356`): title with the model's status tag,
/// then project icon · project · branch · machine · machine symbol, Retry when an upload failed, and trailing
/// hairline divider. Tap opens the draft or pending thread; swipe and the long-press menu offer Discard or Delete.
struct ThreadPendingDraftRow: View {
    @Environment(\.goatPalette) private var palette
    let draft: NewTaskPendingDraft
    var hasProject: Bool = false
    let projectTitle: String?
    var fallbackBranch: String? = nil
    /// RN shows the machine only when more than one environment is saved.
    let machineLabel: String?
    var machineKind: NewTaskEnvironmentOption.Kind? = nil
    var showTrailingDivider: Bool = false
    let onOpen: () -> Void
    let onDiscard: () -> Void
    var onRetryUpload: (() -> Void)? = nil

    private var presentation: ThreadPendingDraftRowPresentation {
        ThreadPendingDraftRowPresentation.resolve(
            draft: draft,
            hasProject: hasProject,
            projectTitle: projectTitle,
            fallbackBranch: fallbackBranch,
            machineLabel: machineLabel,
            machineKind: machineKind,
            showTrailingDivider: showTrailingDivider
        )
    }

    var body: some View {
        let model = presentation
        VStack(spacing: 0) {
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
                if model.showsMetaLine {
                    HStack(spacing: 4) {
                        if let projectIcon = model.projectIconSymbol {
                            // RN `ProjectFavicon` fallback (`folder.fill`, 15pt, `ProjectFavicon.tsx:201-206`).
                            Image(systemName: projectIcon)
                                .font(.system(size: 13))
                                .foregroundStyle(palette.iconMuted.color)
                                .frame(width: 15, height: 15)
                                .accessibilityHidden(true)
                        }
                        if let meta = metaText(model) {
                            meta
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        if let machineSymbol = model.machineSymbol {
                            Image(systemName: machineSymbol)
                                .font(.system(size: 11))
                                .foregroundStyle(palette.iconMuted.color)
                                .accessibilityHidden(true)
                        }
                    }
                }
                if draft.canRetryUpload, let onRetryUpload {
                    Button(action: onRetryUpload) {
                        Text(GoatL10n.string(.actionRetry))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.primary.color)
                            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel(GoatL10n.sourceText("Retry upload"))
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.vertical, 11)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            if model.showTrailingDivider {
                Rectangle()
                    .fill(palette.hairlineColor)
                    .frame(height: GoatTokens.Layout.hairlineWidth)
                    .padding(.leading, GoatTokens.Layout.screenHorizontalPadding)
                    .accessibilityHidden(true)
            }
        }
        .contentShape(Rectangle())
        .onTapGesture(perform: onOpen)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilityLabel(model))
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

    private func metaText(_ model: ThreadPendingDraftRowPresentation) -> Text? {
        var parts: [Text] = []
        if let projectTitle = model.projectTitle, !projectTitle.isEmpty { parts.append(Text(projectTitle)) }
        if let branch = model.branch, !branch.isEmpty { parts.append(Text(branch).font(.caption.monospaced())) }
        if let machineLabel = model.machineLabel, !machineLabel.isEmpty {
            parts.append(Text(machineLabel).foregroundStyle(palette.iconMuted.color))
        }
        guard var line = parts.first else { return nil }
        for part in parts.dropFirst() { line = line + Text(" · ") + part }
        return line
    }

    private func accessibilityLabel(_ model: ThreadPendingDraftRowPresentation) -> String {
        Self.accessibilityLabel(draft: draft, projectTitle: model.projectTitle, branch: model.branch, machineLabel: model.machineLabel)
    }

    static func accessibilityLabel(
        draft: NewTaskPendingDraft,
        projectTitle: String?,
        branch: String? = nil,
        machineLabel: String?
    ) -> String {
        ["\(draft.title), \(draft.statusLabel.lowercased())", projectTitle, branch ?? draft.branch, machineLabel]
            .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ", ")
    }
}

private struct RetryUploadAccessibilityAction: ViewModifier {
    let enabled: Bool
    let onRetry: () -> Void

    func body(content: Content) -> some View {
        if enabled {
            content.accessibilityAction(named: Text(GoatL10n.sourceText("Retry upload")), onRetry)
        } else {
            content
        }
    }
}

/// Discard or Delete from the swipe, the long-press menu and VoiceOver, only where the row allows it.
/// Each asks first (the list's alert), so the swipe button has no destructive role: SwiftUI would take the row away
/// before the answer.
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
                    Button(action: onRemove) { Label(actionLabel, systemImage: "trash") }
                        .tint(tint)
                        .accessibilityLabel("\(actionLabel) \(title)")
                }
        } else {
            content
        }
    }
}


/// A failed pending-creations listing under Unsent: the error, and a retry (the listing is not silently empty).
struct ThreadPendingLoadErrorRow: View {
    @Environment(\.goatPalette) private var palette
    let message: String
    let onRetry: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(message)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button(action: onRetry) {
                Text(GoatL10n.string(.actionRetry))
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.primary.color)
                    .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.borderless)
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 11)
        .listRowInsets(EdgeInsets())
        .listRowSeparator(.hidden)
        .listRowBackground(Color.clear)
    }
}
