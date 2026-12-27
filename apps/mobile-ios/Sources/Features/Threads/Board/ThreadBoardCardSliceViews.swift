import SwiftUI

/// Vertical position of a row emitted directly inside `ThreadBoardScreenView`'s top-level
/// `LazyVStack`, allowing flat `24pt` / `16pt` inset-grouped cards to virtualize every row
/// individually without a monolithic eager `VStack` wrapper.
enum ThreadBoardCardSlicePosition {
    case single
    case top
    case middle
    case bottom

    static func forIndex(_ index: Int, count: Int) -> ThreadBoardCardSlicePosition {
        if count <= 1 { return .single }
        if index <= 0 { return .top }
        if index >= count - 1 { return .bottom }
        return .middle
    }
}

private struct ThreadBoardCardSliceModifier: ViewModifier {
    let position: ThreadBoardCardSlicePosition
    let palette: GoatColorPalette
    let radius: CGFloat
    let backgroundColor: Color?
    let showTopHairline: Bool

    func body(content: Content) -> some View {
        let bw = GoatTokens.Layout.borderWidth
        let fill = backgroundColor ?? palette.card.color
        let sliceShape = UnevenRoundedRectangle(
            topLeadingRadius: (position == .single || position == .top) ? radius : 0,
            bottomLeadingRadius: (position == .single || position == .bottom) ? radius : 0,
            bottomTrailingRadius: (position == .single || position == .bottom) ? radius : 0,
            topTrailingRadius: (position == .single || position == .top) ? radius : 0,
            style: .continuous
        )

        content
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(fill)
            .overlay(alignment: .top) {
                if showTopHairline && (position == .middle || position == .bottom) {
                    Rectangle()
                        .fill(palette.hairlineColor)
                        .frame(height: GoatTokens.Layout.hairlineWidth)
                }
            }
            .overlay {
                switch position {
                case .single:
                    RoundedRectangle(cornerRadius: radius, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: bw)
                case .top:
                    UnevenRoundedRectangle(
                        topLeadingRadius: radius,
                        bottomLeadingRadius: 0,
                        bottomTrailingRadius: 0,
                        topTrailingRadius: radius,
                        style: .continuous
                    )
                    .strokeBorder(palette.border.color, lineWidth: bw)
                    .padding(.bottom, -bw)
                case .middle:
                    Rectangle()
                        .strokeBorder(palette.border.color, lineWidth: bw)
                        .padding(.vertical, -bw)
                case .bottom:
                    UnevenRoundedRectangle(
                        topLeadingRadius: 0,
                        bottomLeadingRadius: radius,
                        bottomTrailingRadius: radius,
                        topTrailingRadius: 0,
                        style: .continuous
                    )
                    .strokeBorder(palette.border.color, lineWidth: bw)
                    .padding(.top, -bw)
                }
            }
            .clipShape(sliceShape)
    }
}

extension View {
    func threadBoardCardSlice(
        _ position: ThreadBoardCardSlicePosition,
        palette: GoatColorPalette,
        radius: CGFloat = GoatTokens.Radius.card,
        backgroundColor: Color? = nil,
        showTopHairline: Bool = true
    ) -> some View {
        modifier(
            ThreadBoardCardSliceModifier(
                position: position,
                palette: palette,
                radius: radius,
                backgroundColor: backgroundColor,
                showTopHairline: showTopHairline
            )
        )
    }
}

// MARK: - Isolated Composer Footer (`LazyHStack` recipients, zero scroll-feed invalidation while typing)

struct ThreadBoardComposerFooterView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    @Bindable var viewModel: ThreadBoardViewModel
    let isReadOnly: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if isReadOnly {
                Text(GoatL10n.sourceText("This board is read-only.", locale: effectiveLocale))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.vertical, 6)
            } else {
                if !viewModel.visibleComposerRecipients.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        LazyHStack(spacing: 6) {
                            recipientButton(label: GoatL10n.sourceText("All agents", locale: effectiveLocale), memberID: nil)
                            ForEach(viewModel.visibleComposerRecipients) { member in
                                recipientButton(label: member.displayName, memberID: member.id)
                            }
                            if viewModel.hiddenComposerRecipientCount > 0 {
                                Button {
                                    viewModel.loadMoreComposerRecipients()
                                } label: {
                                    Text(GoatL10n.sourceText("+\(viewModel.hiddenComposerRecipientCount) more", locale: effectiveLocale))
                                        .font(GoatTokens.Typography.badge)
                                        .fontWeight(.medium)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                        .goatTabularDigits()
                                        .padding(.horizontal, 10)
                                        .frame(
                                            minWidth: GoatTokens.Layout.minTouchTarget,
                                            minHeight: GoatTokens.Layout.minTouchTarget
                                        )
                                        .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel(GoatL10n.sourceText("Show more recipient agents", locale: effectiveLocale))
                            }
                        }
                    }
                    .frame(height: GoatTokens.Layout.minTouchTarget)
                }

                HStack(spacing: 8) {
                    Button {
                        viewModel.draft.isUrgent.toggle()
                    } label: {
                        HStack(spacing: 4) {
                            Image(
                                systemName: viewModel.draft.isUrgent
                                    ? "exclamationmark.circle.fill"
                                    : "exclamationmark.circle"
                            )
                            .font(.system(size: 14, weight: .medium))
                            Text(GoatL10n.sourceText("Urgent", locale: effectiveLocale))
                                .font(GoatTokens.Typography.badge)
                        }
                        .foregroundStyle(
                            viewModel.draft.isUrgent ? palette.danger.color : palette.foregroundMuted.color
                        )
                        .padding(.horizontal, 8)
                        .frame(
                            minWidth: GoatTokens.Layout.minTouchTarget,
                            minHeight: GoatTokens.Layout.minTouchTarget
                        )
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(GoatL10n.sourceText("Mark post urgent", locale: effectiveLocale))
                    .accessibilityAddTraits(viewModel.draft.isUrgent ? .isSelected : [])

                    TextField(GoatL10n.sourceText("Post an update or instruction…", locale: effectiveLocale), text: $viewModel.draft.body)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .textFieldStyle(.plain)
                        #if os(iOS)
                        .submitLabel(.send)
                        #endif
                        .onSubmit {
                            Task { _ = await viewModel.submitDraft() }
                        }
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .accessibilityLabel(GoatL10n.sourceText("Board message", locale: effectiveLocale))

                    Button {
                        Task { _ = await viewModel.submitDraft() }
                    } label: {
                        ZStack {
                            Circle()
                                .fill(palette.primary.color.opacity(viewModel.canSubmitDraft ? 1.0 : 0.35))
                                .frame(width: 34, height: 34)
                            if viewModel.isPosting {
                                ProgressView()
                                    .tint(palette.primaryForeground.color)
                            } else {
                                Image(systemName: "arrow.up")
                                    .font(.system(size: 15, weight: .semibold))
                                    .foregroundStyle(palette.primaryForeground.color)
                            }
                        }
                        .goatMinTouchTarget()
                    }
                    .buttonStyle(.plain)
                    .disabled(!viewModel.canSubmitDraft)
                    .accessibilityLabel(GoatL10n.sourceText("Post to board", locale: effectiveLocale))
                }
                .padding(.horizontal, 6)
                .goatCardStyle(palette, radius: GoatTokens.Radius.card)
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 10)
        .background(palette.screen.color)
    }

    private func recipientButton(label: String, memberID: String?) -> some View {
        let selected = viewModel.draft.targetMemberID == memberID
        return Button {
            viewModel.draft.targetMemberID = memberID
        } label: {
            Text(label)
                .font(GoatTokens.Typography.badge)
                .fontWeight(selected ? .semibold : .regular)
                .foregroundStyle(selected ? palette.foreground.color : palette.foregroundMuted.color)
                .padding(.horizontal, 10)
                .frame(
                    minWidth: GoatTokens.Layout.minTouchTarget,
                    minHeight: GoatTokens.Layout.minTouchTarget
                )
                .background(selected ? palette.rowSelected.color : Color.clear)
                .clipShape(Capsule())
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}
