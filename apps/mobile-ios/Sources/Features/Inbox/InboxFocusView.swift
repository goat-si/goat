import SwiftUI

/// Single-item Focus triage (`InboxTabScreen.tsx` focus block).
struct InboxFocusView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var viewModel: InboxViewModel
    let item: InboxDecisionItem
    let position: Int
    let total: Int
    /// RN `thread?.title ?? current.routing.threadTitle ?? "GOAT"` (InboxTabScreen.tsx:1082).
    let threadLabel: String
    let machineLabel: String
    let queue: [InboxDecisionItem]
    /// Ids of the requests the filters show; Next skips the rest.
    var shownIDs: Set<String> = []
    let routes: InboxRoutes
    let client: any GoatCoreClientProtocol
    let onRefresh: @MainActor () async -> Void
    let onOpenThread: () -> Void

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        let showsNext = inboxFocusShowsNext(position: position, queueCount: total)
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Circle()
                    .fill(palette.attention.color)
                    .frame(width: 8, height: 8)
                    .accessibilityHidden(true)
                // RN WorkspaceBotGlyph shape="goat" size 18 (InboxTabScreen.tsx:1077).
                GoatBotGlyphView(size: 18, inkColor: palette.icon.color, eyeColor: palette.screen.color)
                    .accessibilityHidden(true)
                Text("\(threadLabel) · \(machineLabel)")
                    .goatScaledFont(size: 13, weight: .medium)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatSingleLineLabel()
                Spacer(minLength: 8)
                Text(inboxFocusStatusLabel(position: position, total: total, locale: effectiveLocale))
                    .goatScaledFont(size: 13)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
            .padding(.horizontal, 4)
            if let parent = item.parentTitle, !parent.isEmpty {
                Text(InboxRequestCopy.askedBy(parent, effectiveLocale))
                    .goatScaledFont(size: 12)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 4)
            }
            if item.routedToParent {
                Text(InboxRequestCopy.handledFirst(by: item.parentTitle, effectiveLocale))
                    .goatScaledFont(size: 14)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 4)
            }
            if let escalation = item.escalation {
                Text(InboxRequestCopy.handedOver(by: escalation.by, reason: escalation.reason, effectiveLocale))
                    .goatScaledFont(size: 14)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 4)
            }
            focusBody
            if let error = viewModel.itemErrors[item.id] {
                Text(error)
                    .goatScaledFont(size: 14)
                    .foregroundStyle(palette.danger.color)
            }
            HStack(spacing: 8) {
                let secondaryPill = RNWorkspaceSurfaces.rnSecondaryPill(for: palette)
                if showsNext {
                    // RN secondary Buttons (`Button.tsx`: min-h-12 px-6 bg-secondary borderless capsule).
                    GoatCardActionButton(
                        GoatL10n.sourceText("Next", locale: effectiveLocale),
                        isDisabled: viewModel.inFlightItemIDs.contains(item.id),
                        horizontalPadding: 20,
                        minHeight: 48,
                        background: secondaryPill
                    ) {
                        viewModel.advanceFocus(in: queue, matching: { shownIDs.isEmpty || shownIDs.contains($0.id) })
                    }
                }
                let openThreadLabel = GoatL10n.string(
                    .threadsOpen,
                    locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
                )
                if openThreadLabel == "Open thread" {
                    GoatCardActionButton("Open thread", horizontalPadding: 20, minHeight: 48, background: secondaryPill, action: onOpenThread)
                } else {
                    GoatCardActionButton(openThreadLabel, horizontalPadding: 20, minHeight: 48, background: secondaryPill, action: onOpenThread)
                }
            }
            Text(InboxRequestCopy.openForAttachments(effectiveLocale))
                .goatScaledFont(size: 13)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, 4)
        }
    }

    private var focusBody: some View {
        InboxExpandedBody(
            viewModel: viewModel,
            item: item,
            queue: queue,
            routes: routes,
            client: client,
            onRefresh: onRefresh,
            onOpenThread: onOpenThread,
            presentation: .focus
        )
    }
}
