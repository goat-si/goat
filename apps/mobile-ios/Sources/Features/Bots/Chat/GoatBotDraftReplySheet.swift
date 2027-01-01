import SwiftUI

/// Review, edit, send or discard one proactive draft reply (RN MobileProactiveBriefingCard.tsx draft modal).
struct GoatBotDraftReplySheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel
    let reply: GoatBotDraftReply
    @State private var asksToDiscard = false

    private var hasChanges: Bool { reply.text != reply.draft.text }

    private var copy: GoatBotParityCopy { GoatBotParityCopy(GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text(copy.channel(reply.channel, platform: reply.draft.platform))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                    if !reply.draft.sourceExcerpt.isEmpty {
                        VStack(alignment: .leading, spacing: 4) {
                            if !reply.draft.authorLabel.isEmpty {
                                Text(reply.draft.authorLabel)
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                            Text(InlineMarkScanner.strip(reply.draft.sourceExcerpt))
                                .font(.footnote)
                                .foregroundStyle(palette.foreground.color)
                                .textSelection(.enabled)
                        }
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .goatBotHomeCard(palette)
                    }
                    Text(copy.draftNotice)
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                    TextEditor(text: Binding(get: { reply.text }, set: { viewModel.editDraftReply($0) }))
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                        .scrollContentBackground(.hidden)
                        .frame(minHeight: 140)
                        .padding(10)
                        .goatBotHomeCard(palette)
                        .disabled(reply.isSending)
                        .accessibilityLabel(copy.draftMessage)
                    if reply.isPreparing {
                        Text(copy.preparingDraft)
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    if let error = reply.error {
                        Text(error)
                            .font(.caption)
                            .foregroundStyle(palette.danger.color)
                            .fixedSize(horizontal: false, vertical: true)
                        if reply.challenge == nil {
                            GoatBotActionChip(label: copy.checkAgain, isDisabled: reply.isPreparing || reply.isSending) {
                                Task { await viewModel.prepareDraftReply() }
                            }
                        }
                    }
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .background(palette.screen.color.ignoresSafeArea())
            .safeAreaInset(edge: .bottom) { actions }
            .navigationTitle(copy.draftReply)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(copy.close) { if hasChanges { asksToDiscard = true } else { viewModel.closeDraftReply() } }.disabled(reply.isSending)
                }
            }
        }
        .goatKeepsUnsavedText(hasChanges, isBusy: reply.isSending, asksToDiscard: $asksToDiscard) { viewModel.closeDraftReply() }
    }

    private var actions: some View {
        HStack(spacing: 12) {
            GoatBotPillButton(label: copy.discard, isPrimary: false, isDisabled: reply.isSending) {
                Task { await viewModel.discardDraftReply() }
            }
            Spacer(minLength: 0)
            GoatBotPillButton(label: reply.isSending ? copy.sendingReply : copy.sendReply, isPrimary: true, isDisabled: !reply.canSend) {
                Task { await viewModel.sendDraftReply() }
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 8)
        .background(palette.screen.color)
    }
}
