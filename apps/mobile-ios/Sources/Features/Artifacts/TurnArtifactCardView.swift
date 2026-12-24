import SwiftUI

/// Title-only turn artifact chip that opens the viewer (RN `features/threads/TurnArtifactChip.tsx:10-24`):
/// 44pt, 12pt radius, hairline border on the card surface, the title in body ink. A pending item resolves its
/// artifact id from the kept tool output first and shows nothing until it has one.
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

    /// An artifact without a title of its own is called "Artifact" by the code that reads the turn.
    private func shownTitle(_ item: GoatTurnArtifactItem) -> String {
        item.title.isEmpty || item.title == "Artifact" ? GoatL10n.sourceText("Artifact") : item.title
    }

    public var body: some View {
        Group {
            if activeItem.isResolved {
                Button {
                    onOpen(activeItem)
                } label: {
                    Text(shownTitle(activeItem))
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                        .multilineTextAlignment(.leading)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(palette.card.color))
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Open \(shownTitle(activeItem))"))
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
}

/// Convenience alias matching RN component name `TurnArtifactChip`.
public typealias TurnArtifactChip = TurnArtifactChipView

/// The chips under a settled turn's last reply (RN `turnArtifactCards.tsx:10-16`: `mt-2 gap-1.5`), hidden for a
/// remote machine's thread (`decodeRemoteMachineThreadId`).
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
            VStack(alignment: .leading, spacing: 6) {
                ForEach(items) { item in
                    TurnArtifactChipView(item: item, resolveOutput: resolveOutput, onOpen: onOpen)
                }
            }
            .padding(.top, 8)
        }
    }
}
