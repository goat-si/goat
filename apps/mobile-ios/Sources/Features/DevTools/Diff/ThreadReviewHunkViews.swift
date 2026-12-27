import SwiftUI

/// The menu in a hunk's header: Stage and Revert, or Unstage for staged changes.
struct ReviewHunkActionsMenu: View {
    @Environment(\.goatPalette) private var palette
    let requests: [ThreadReviewHunkRequest]
    let isRunning: Bool
    let isBlocked: Bool
    let locale: Locale
    let onChoose: (ThreadReviewHunkRequest) -> Void

    var body: some View {
        if isRunning {
            ProgressView()
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
        } else {
            Menu {
                ForEach(requests) { request in
                    Button(role: request.action == .revert ? .destructive : nil) {
                        onChoose(request)
                    } label: {
                        Text(ThreadReviewHunkL10n.action(request.action, locale: locale))
                    }
                }
            } label: {
                Image(systemName: "ellipsis")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
            }
            .menuIndicator(.hidden)
            .buttonStyle(GoatPlainChromeButtonStyle())
            .disabled(isBlocked)
            .accessibilityLabel(ThreadReviewHunkL10n.menuLabel(locale: locale))
        }
    }
}

/// The row that shows more unchanged lines around a hunk.
struct ReviewContextGapRow: View {
    @Environment(\.goatPalette) private var palette
    let gap: ThreadReviewContextGap
    let isLoading: Bool
    let isBlocked: Bool
    let locale: Locale
    let onExpand: (ThreadReviewContextModel.Edge) -> Void

    private var step: Int { ThreadReviewContextModel.step }

    var body: some View {
        HStack(spacing: 4) {
            if isLoading {
                ProgressView()
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            } else if let hidden = gap.hidden, hidden <= step {
                button(ThreadReviewHunkL10n.showLines(hidden, locale: locale), symbol: "arrow.up.and.down", edge: gap.isLast ? .top : .bottom)
            } else {
                if !gap.isFirst {
                    button(
                        gap.hidden == nil
                            ? ThreadReviewHunkL10n.showMoreBelow(locale: locale)
                            : ThreadReviewHunkL10n.showBelow(step, locale: locale),
                        symbol: "arrow.down", edge: .top
                    )
                }
                if !gap.isLast {
                    button(ThreadReviewHunkL10n.showAbove(step, locale: locale), symbol: "arrow.up", edge: .bottom)
                }
            }
            Spacer(minLength: 0)
        }
        .padding(.leading, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.diffHunkSurface.color)
    }

    private func button(_ title: String, symbol: String, edge: ThreadReviewContextModel.Edge) -> some View {
        Button {
            onExpand(edge)
        } label: {
            HStack(spacing: 6) {
                Image(systemName: symbol)
                    .font(.system(size: 12, weight: .semibold))
                    .accessibilityHidden(true)
                Text(title)
                    .font(.system(size: 12, weight: .medium))
            }
            .foregroundStyle(palette.foregroundMuted.color)
            .padding(.horizontal, 8)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(isBlocked)
    }
}

/// What the last hunk action did, with Undo, or why it did not work.
struct ReviewHunkNoticeBar: View {
    @Environment(\.goatPalette) private var palette
    let notice: ThreadReviewHunkActionModel.Notice
    let isBusy: Bool
    let locale: Locale
    let onUndo: () -> Void
    let onDismiss: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            switch notice {
            case .done(let action, let path, _):
                VStack(alignment: .leading, spacing: 2) {
                    Text(ThreadReviewHunkL10n.done(action, locale: locale))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text(path)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if isBusy {
                    ProgressView()
                } else {
                    Button(ThreadReviewHunkL10n.undo(locale: locale), action: onUndo)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .buttonStyle(GoatPlainChromeButtonStyle())
                        .goatMinTouchTarget()
                }
            case .failed(let message):
                Text(ThreadReviewHunkL10n.displayedError(message, locale: locale))
                    .font(.subheadline)
                    .foregroundStyle(palette.danger.color)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            Button(action: onDismiss) {
                Image(systemName: "xmark")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(palette.icon.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .accessibilityLabel(ThreadReviewHunkL10n.dismiss(locale: locale))
        }
        .padding(.leading, 16)
        .padding(.trailing, 4)
        .padding(.vertical, 6)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .padding(.horizontal, 12)
        .padding(.bottom, 12)
    }
}

/// Asks before a hunk is taken out of the working tree.
struct ReviewRevertHunkAlert: ViewModifier {
    let viewModel: ThreadReviewViewModel
    let locale: Locale

    func body(content: Content) -> some View {
        content.alert(
            ThreadReviewHunkL10n.revertTitle(locale: locale),
            isPresented: Binding(
                get: { viewModel.hunkActions.pendingRevert != nil },
                set: { if !$0 { viewModel.hunkActions.cancelRevert() } }
            ),
            presenting: viewModel.hunkActions.pendingRevert
        ) { request in
            Button(ThreadReviewHunkL10n.cancel(locale: locale), role: .cancel) {}
            Button(ThreadReviewHunkL10n.action(.revert, locale: locale), role: .destructive) {
                Task { await viewModel.confirmRevert(request) }
            }
        } message: { request in
            Text(ThreadReviewHunkL10n.revertMessage(path: request.path, locale: locale))
        }
    }
}
