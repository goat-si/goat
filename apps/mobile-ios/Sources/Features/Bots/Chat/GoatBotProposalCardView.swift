import SwiftUI

/// Recessed Precision monochrome proposal card for Bot Chat (RN `GoatBotProposalCard.tsx` parity):
/// renders proposed bot identity (face/emoji + name), purpose, reason, expandable instructions/details,
/// single-flight Accept / Dismiss / Later actions, error feedback, and settled/expired status.
struct GoatBotProposalCardView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Binding var instructionsExpanded: Bool

    let proposal: GoatBotProposal
    let effectiveStatus: GoatBotProposalStatus
    let isExpired: Bool
    let isDeferred: Bool
    let isSaving: Bool
    let canResolve: Bool
    let errorText: String?
    let onAccept: () -> Void
    let onDismiss: () -> Void
    let onDefer: () -> Void
    let onRestoreDeferred: () -> Void
    var onWillToggleDisclosure: (() -> Void)? = nil

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var showsActionButtons: Bool {
        effectiveStatus == .pending && !isExpired && canResolve
    }

    var body: some View {
        if isDeferred && effectiveStatus == .pending && !isExpired {
            deferredBar
        } else {
            fullCard
        }
    }

    private var deferredBar: some View {
        HStack(spacing: 10) {
            Image(systemName: "clock")
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(GoatBotProposalCopy.deferredLabel(name: proposal.name, locale: effectiveLocale))
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
            Spacer(minLength: 8)
            Button(action: onRestoreDeferred) {
                Text(GoatBotProposalCopy.showDeferred(locale: effectiveLocale))
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 10)
                    .frame(minHeight: 32)
                    .background(palette.recessedTray.color, in: Capsule())
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
    }

    private var fullCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            headerRow
            if !proposal.purpose.isEmpty {
                Text(proposal.purpose)
                    .font(.subheadline)
                    .foregroundStyle(palette.foreground.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !proposal.reason.isEmpty {
                Text(proposal.reason)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let instructions = proposal.instructions, !instructions.isEmpty {
                instructionsBlock(instructions)
            }
            if let errorText, !errorText.isEmpty {
                Text(errorText)
                    .font(.footnote)
                    .foregroundStyle(palette.danger.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            footerRow
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
    }

    private var headerRow: some View {
        HStack(spacing: 10) {
            if let face = proposal.face {
                BotFaceAvatarView(
                    face: face,
                    botID: proposal.proposalID,
                    isMain: false,
                    machineID: nil,
                    size: 32,
                    eyeColor: palette.groupedCard.color,
                    loadAvatar: nil
                )
            } else if let emoji = proposal.avatarEmoji, !emoji.isEmpty {
                Text(emoji)
                    .font(.system(size: 20))
                    .frame(width: 32, height: 32)
                    .background(palette.recessedTray.color, in: Circle())
                    .accessibilityHidden(true)
            } else {
                Image(systemName: "person.crop.circle.badge.plus")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 32, height: 32)
                    .background(palette.recessedTray.color, in: Circle())
                    .accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(GoatBotProposalCopy.badge(locale: effectiveLocale))
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                Text(proposal.name)
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(2)
                    .accessibilityAddTraits(.isHeader)
            }
            Spacer(minLength: 0)
        }
    }

    @ViewBuilder
    private func instructionsBlock(_ instructions: String) -> some View {
        let isLong = instructions.count > 140 || instructions.contains("\n")
        VStack(alignment: .leading, spacing: 4) {
            if isLong {
                Button {
                    onWillToggleDisclosure?()
                    var transaction = Transaction()
                    transaction.disablesAnimations = true
                    withTransaction(transaction) {
                        instructionsExpanded.toggle()
                    }
                } label: {
                    HStack(spacing: 6) {
                        Text(instructionsExpanded
                            ? GoatBotProposalCopy.hideDetails(locale: effectiveLocale)
                            : GoatBotProposalCopy.showDetails(locale: effectiveLocale))
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(palette.foreground.color)
                        Image(systemName: instructionsExpanded ? "chevron.up" : "chevron.down")
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .accessibilityHidden(true)
                    }
                    .frame(minHeight: 32, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                if instructionsExpanded {
                    instructionsBody(instructions)
                }
            } else {
                Text(GoatBotProposalCopy.instructionsTitle(locale: effectiveLocale))
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                instructionsBody(instructions)
            }
        }
    }

    private func instructionsBody(_ instructions: String) -> some View {
        Text(instructions)
            .font(.footnote)
            .foregroundStyle(palette.foreground.color)
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder
    private var footerRow: some View {
        if showsActionButtons {
            HStack(spacing: 10) {
                Button(action: onAccept) {
                    HStack(spacing: 6) {
                        if isSaving {
                            ProgressView()
                                .controlSize(.small)
                        }
                        Text(GoatBotProposalCopy.accept(locale: effectiveLocale))
                            .font(.subheadline.weight(.semibold))
                    }
                    .foregroundStyle(palette.primaryForeground.color)
                    .padding(.horizontal, 16)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.primary.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
                .buttonStyle(.plain)
                .disabled(isSaving)

                Button(action: onDismiss) {
                    Text(GoatBotProposalCopy.dismiss(locale: effectiveLocale))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 14)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.screen.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 10, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                        )
                }
                .buttonStyle(.plain)
                .disabled(isSaving)

                Spacer(minLength: 4)

                Button(action: onDefer) {
                    Text(GoatBotProposalCopy.deferAction(locale: effectiveLocale))
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.horizontal, 8)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                .disabled(isSaving)
            }
        } else {
            Text(GoatBotProposalCopy.statusLabel(
                status: effectiveStatus,
                expired: isExpired,
                canResolve: canResolve,
                locale: effectiveLocale
            ))
            .font(.footnote.weight(.medium))
            .foregroundStyle(palette.foregroundMuted.color)
            .frame(minHeight: 24, alignment: .leading)
        }
    }
}

/// Docked stack of standalone pending proposals (from `list_bot_proposals`) shown above the composer.
struct GoatBotProposalCardsStack: View {
    let viewModel: GoatBotFullViewModel

    var body: some View {
        VStack(spacing: 8) {
            ForEach(viewModel.standaloneProposals) { proposal in
                GoatBotProposalCardView(
                    instructionsExpanded: viewModel.isDetailOpen(proposal.proposalID),
                    proposal: proposal,
                    effectiveStatus: viewModel.effectiveProposalStatus(proposal),
                    isExpired: viewModel.isProposalExpired(proposal),
                    isDeferred: viewModel.isProposalDeferred(proposal.proposalID),
                    isSaving: viewModel.proposalsInFlight.contains(proposal.proposalID),
                    canResolve: viewModel.canResolveProposal(proposal) || viewModel.proposalsInFlight.contains(proposal.proposalID),
                    errorText: viewModel.proposalErrors[proposal.proposalID],
                    onAccept: { Task { await viewModel.resolveProposal(proposal, accept: true) } },
                    onDismiss: { Task { await viewModel.resolveProposal(proposal, accept: false) } },
                    onDefer: { viewModel.deferProposal(proposal) },
                    onRestoreDeferred: { viewModel.restoreDeferredProposal(proposal.proposalID) }
                )
            }
        }
        .padding(.horizontal, GoatBotFullMetrics.feedGutter)
        .padding(.vertical, 6)
    }
}
