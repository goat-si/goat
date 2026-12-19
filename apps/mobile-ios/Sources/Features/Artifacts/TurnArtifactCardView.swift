import SwiftUI

/// Inline turn artifact card matching RN `turnArtifactCards.tsx` and `DESIGN.md` `PHIL-02` / `PHIL-03`.
///
/// Design invariants:
/// - Single bordered `16pt` card (`GoatTokens.Radius.card`), zero nested pill/card soup (`PHIL-01`).
/// - Monochrome kind icon tile + concise title/detail + quiet word-only status (`Created`, `Updated`, `Saved`, `Offline`).
/// - Strictly ZERO green/blue status dots (Bundle A5 / `PHIL-03`).
/// - Supports lazy output resolution (`resolveOutput`) for pending tool items (`TurnArtifactChip.tsx:14-23`).
public struct TurnArtifactCardView: View {
    @Environment(\.goatPalette) private var palette
    public let item: GoatTurnArtifactItem
    public let resolveOutput: (@Sendable (String) async -> String?)?
    public let onOpen: (GoatTurnArtifactItem) -> Void

    @State private var resolvedItem: GoatTurnArtifactItem?

    public init(
        item: GoatTurnArtifactItem,
        resolveOutput: (@Sendable (String) async -> String?)? = nil,
        onOpen: @escaping (GoatTurnArtifactItem) -> Void
    ) {
        self.item = item
        self.resolveOutput = resolveOutput
        self.onOpen = onOpen
    }

    private var activeItem: GoatTurnArtifactItem {
        resolvedItem ?? item
    }

    public var body: some View {
        Group {
            if activeItem.isResolved {
                Button {
                    onOpen(activeItem)
                } label: {
                    cardContent(for: activeItem, interactive: true)
                }
                .buttonStyle(.plain)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(accessibilityLabelText(for: activeItem))
                .accessibilityHint("Opens artifact viewer")
            } else {
                cardContent(for: activeItem, interactive: false)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel("\(activeItem.title), \(activeItem.detailSummary)")
            }
        }
        .task(id: item.pendingSourceItemId) {
            guard !item.isResolved,
                  let sourceId = item.pendingSourceItemId,
                  let resolveOutput else {
                return
            }
            if let outputJSON = await resolveOutput(sourceId),
               let next = GoatTurnArtifactProjector.resolvePendingItem(item, from: outputJSON) {
                resolvedItem = next
            }
        }
    }

    private func cardContent(for displayItem: GoatTurnArtifactItem, interactive: Bool) -> some View {
        HStack(spacing: 12) {
            Image(systemName: displayItem.kind.sfSymbol)
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(palette.icon.color)
                .frame(width: 36, height: 36)
                .background(palette.groupedCard.color)
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 2) {
                Text(displayItem.title)
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)

                Text(displayItem.detailSummary)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                    .goatTabularDigits()
            }

            Spacer(minLength: 8)

            // PHIL-02 / PHIL-03: quiet word status only — zero green/blue/gray dot.
            Text(displayItem.changeStatus.quietLabel)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)

            if interactive {
                Image(systemName: "chevron.right")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .frame(minHeight: 56)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
        .contentShape(Rectangle())
    }

    private func accessibilityLabelText(for displayItem: GoatTurnArtifactItem) -> String {
        var parts = ["Open \(displayItem.title)", displayItem.kind.displayLabel]
        if let version = displayItem.version {
            parts.append("version \(version)")
        }
        parts.append(displayItem.changeStatus.quietLabel)
        return parts.joined(separator: ", ")
    }
}

/// Compact inline artifact chip matching RN `TurnArtifactChip.tsx` with `>=44pt` touch floor.
/// Supports lazy resolution of pending tool outputs via `resolveOutput` (mirrors `useTurnItemDetail`).
public struct TurnArtifactChipView: View {
    @Environment(\.goatPalette) private var palette
    public let item: GoatTurnArtifactItem
    public let resolveOutput: (@Sendable (String) async -> String?)?
    public let onOpen: (GoatTurnArtifactItem) -> Void

    @State private var resolvedItem: GoatTurnArtifactItem?

    public init(
        item: GoatTurnArtifactItem,
        resolveOutput: (@Sendable (String) async -> String?)? = nil,
        onOpen: @escaping (GoatTurnArtifactItem) -> Void
    ) {
        self.item = item
        self.resolveOutput = resolveOutput
        self.onOpen = onOpen
    }

    private var activeItem: GoatTurnArtifactItem {
        resolvedItem ?? item
    }

    public var body: some View {
        Group {
            if activeItem.isResolved {
                Button {
                    onOpen(activeItem)
                } label: {
                    HStack(spacing: 7) {
                        Image(systemName: activeItem.kind.sfSymbol)
                            .font(.system(size: 13, weight: .medium))
                            .foregroundStyle(palette.iconMuted.color)
                            .accessibilityHidden(true)

                        Text(activeItem.title)
                            .font(GoatTokens.Typography.pill)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)

                        if let version = activeItem.version {
                            Text("v\(version)")
                                .font(GoatTokens.Typography.badge)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .goatTabularDigits()
                        }
                    }
                    .padding(.horizontal, 12)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .goatCardStyle(palette, radius: 12)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(chipAccessibilityLabel(for: activeItem))
                .accessibilityHint("Opens artifact viewer")
            }
        }
        .task(id: item.pendingSourceItemId) {
            guard !item.isResolved,
                  let sourceId = item.pendingSourceItemId,
                  let resolveOutput else {
                return
            }
            if let outputJSON = await resolveOutput(sourceId),
               let next = GoatTurnArtifactProjector.resolvePendingItem(item, from: outputJSON) {
                resolvedItem = next
            }
        }
    }

    private func chipAccessibilityLabel(for item: GoatTurnArtifactItem) -> String {
        if let version = item.version {
            return "Open \(item.title), \(item.kind.displayLabel), version \(version)"
        }
        return "Open \(item.title), \(item.kind.displayLabel)"
    }
}

/// Convenience alias matching RN component name `TurnArtifactChip`.
public typealias TurnArtifactChip = TurnArtifactChipView

/// Vertical stack of inline turn artifact cards attached under a completed agent turn.
/// Mirrors RN `turnArtifactCards.tsx` including remote-machine thread suppression (`decodeRemoteMachineThreadId`)
/// and lazy pending-item detail output resolution (`resolveOutput`).
public struct TurnArtifactCardsStackView: View {
    public let items: [GoatTurnArtifactItem]
    public let threadId: String?
    public let resolveOutput: (@Sendable (String) async -> String?)?
    public let onOpen: (GoatTurnArtifactItem) -> Void

    public init(
        items: [GoatTurnArtifactItem],
        threadId: String? = nil,
        resolveOutput: (@Sendable (String) async -> String?)? = nil,
        onOpen: @escaping (GoatTurnArtifactItem) -> Void
    ) {
        self.items = items
        self.threadId = threadId
        self.resolveOutput = resolveOutput
        self.onOpen = onOpen
    }

    /// Projects completed tool activities for `runId` using `GoatTurnArtifactProjector` (1:1 RN `TurnArtifactCards`).
    public init(
        runId: String?,
        threadId: String?,
        machineName: String? = nil,
        activities: [GoatTurnToolActivity],
        resolveOutput: (@Sendable (String) async -> String?)? = nil,
        onOpen: @escaping (GoatTurnArtifactItem) -> Void
    ) {
        self.threadId = threadId
        self.resolveOutput = resolveOutput
        self.onOpen = onOpen
        if let runId, !GoatTurnArtifactProjector.isRemoteMachineThreadID(threadId) {
            let grouped = GoatTurnArtifactProjector.collectByRun(
                activities: activities,
                threadId: threadId,
                machineName: machineName
            )
            self.items = grouped[runId] ?? []
        } else {
            self.items = []
        }
    }

    public var body: some View {
        if !GoatTurnArtifactProjector.isRemoteMachineThreadID(threadId), !items.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(items) { item in
                    TurnArtifactCardView(
                        item: item,
                        resolveOutput: resolveOutput,
                        onOpen: onOpen
                    )
                }
            }
        }
    }
}
