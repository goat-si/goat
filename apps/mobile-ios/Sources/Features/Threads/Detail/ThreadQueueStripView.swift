import SwiftUI

/// Compact, expandable queued-messages strip rendered in Thread Detail above the composer (S2-10).
/// Host-queued inputs (`hostQueuedInputs`) expose Steer now / Move up / Move down wired to
/// `promoteQueuedToSteer` and `reorderQueuedMessages`; local offline outbox entries expose Edit / Remove.
/// This is the thread's one sign of waiting messages, so it also says why they wait.
struct ThreadQueueStripView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Bindable var viewModel: ThreadDetailViewModel
    @Environment(\.locale) private var environmentLocale
    @State private var isExpanded = false

    private var totalQueuedCount: Int {
        viewModel.hostQueuedInputs.count + viewModel.outboxEntries.count
    }

    var body: some View {
        let hostQueued = viewModel.hostQueuedInputs
        let localOutbox = viewModel.outboxEntries
        let hold = viewModel.queueHoldState
        let countLabel = ThreadQueueHoldL10n.queuedCount(totalQueuedCount, locale: locale)
        if totalQueuedCount > 0 {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 0) {
                    Button {
                        haptics?.selectionTick()
                        withAnimation(.snappy(duration: 0.18)) { isExpanded.toggle() }
                    } label: {
                        HStack(spacing: 8) {
                            Image(systemName: "list.number")
                                .font(.system(size: 13, weight: .semibold))
                                .foregroundStyle(palette.foregroundMuted.color)
                            Text(countLabel)
                                .font(.system(size: 13, weight: .semibold))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                            if viewModel.canHoldQueue, hold.isHeld {
                                Text(ThreadQueueHoldL10n.heldBadge(locale: locale))
                                    .font(GoatTokens.Typography.badge)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 1)
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 5, style: .continuous)
                                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                                    )
                            }
                            Spacer(minLength: 8)
                            Image(systemName: isExpanded ? "chevron.down" : "chevron.up")
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(countLabel)
                    .accessibilityValue(viewModel.canHoldQueue && hold.isHeld ? ThreadQueueHoldL10n.heldBadge(locale: locale) : "")
                    if viewModel.canHoldQueue { holdButton(hold, locale: locale) }
                }
                if hold.showsConflict {
                    Text(ThreadQueueHoldL10n.conflict(locale: locale))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.horizontal, 12)
                        .padding(.bottom, isExpanded ? 0 : 8)
                }

                if let note = viewModel.queuedOfflineNote(locale: locale) {
                    Text(note)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.horizontal, 12)
                        .padding(.bottom, isExpanded ? 0 : 8)
                }

                if isExpanded {
                    VStack(spacing: 6) {
                        ForEach(Array(hostQueued.enumerated()), id: \.element.id) { index, input in
                            if input.isFromPerson {
                                hostQueuedRow(input: input, index: index, count: hostQueued.count)
                            } else {
                                ThreadQueuedDeliveryRowView(input: input)
                            }
                        }
                        ForEach(localOutbox) { entry in
                            localOutboxRow(entry: entry)
                        }
                    }
                    .padding(.horizontal, 10)
                    .padding(.bottom, 10)
                }
            }
            .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(ThreadRNFeedStyle.cardAlt(for: palette).color))
            .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
            .padding(.horizontal, 16)
            .padding(.bottom, 8)
            .threadFeedTapExcluded()
        }
    }

    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }

    /// Hold keeps queued messages from starting on their own (web ComposerQueuedMessages.tsx:240-266).
    private func holdButton(_ hold: ThreadQueueHoldState, locale: Locale) -> some View {
        let isDisabled = hold.isBusy || viewModel.isQueueMutating
        return Button {
            haptics?.selectionTick()
            Task { await viewModel.setQueueHeld(!hold.isHeld) }
        } label: {
            Label(ThreadQueueHoldL10n.holdButton(held: hold.isHeld, locale: locale), systemImage: hold.isHeld ? "play" : "pause")
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 12)
                .frame(minHeight: 32)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
        .opacity(isDisabled ? 0.35 : 1)
        .accessibilityLabel(ThreadQueueHoldL10n.holdAccessibility(held: hold.isHeld, locale: locale))
    }

    private func hostQueuedRow(input: ThreadQueuedInputSummary, index: Int, count: Int) -> some View {
        let isEditing = viewModel.editingQueuedEntry?.id == input.inputID
        let controls = ThreadQueueControlLogic.rowControls(
            index: index,
            count: count,
            busy: viewModel.isQueueMutating || viewModel.inFlightOutboxIDs.contains(input.inputID),
            isEditing: isEditing,
            canReorder: viewModel.canUseThreadOpsControl && count > 1 && !viewModel.isMachineOffline,
            canPromoteToSteer: viewModel.canSteerQueued(input)
        )
        return HStack(alignment: .center, spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                if let quote = input.quotedText.quote { GoatQueuedQuoteView(quote: quote) }
                Text(input.quotedText.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? ThreadQueueHoldL10n.queuedMessage(locale) : ThreadUserMessageText.plain(input.quotedText.body))
                    .font(.system(size: 14))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(2)
                if let refusal = viewModel.turnControl.steerRefusals[input.inputID] {
                    Text(refusal)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.danger.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            HStack(spacing: 2) {
                if controls.canPromoteToSteer {
                    iconButton("arrow.turn.left.up", label: GoatL10n.sourceText("Steer now", locale: locale), disabled: false) {
                        Task { _ = await viewModel.promoteQueuedMessageToSteer(id: input.inputID) }
                    }
                }
                if count > 1 {
                    iconButton("chevron.up", label: ThreadQueueHoldL10n.moveUp(locale), disabled: !controls.canMoveUp) {
                        Task { _ = await viewModel.moveQueuedMessageUp(id: input.inputID) }
                    }
                    iconButton("chevron.down", label: ThreadQueueHoldL10n.moveDown(locale), disabled: !controls.canMoveDown) {
                        Task { _ = await viewModel.moveQueuedMessageDown(id: input.inputID) }
                    }
                }
                iconButton("pencil", label: ThreadQueueHoldL10n.edit(locale), disabled: !controls.canEdit || viewModel.isMachineOffline) {
                    viewModel.beginEditingHostQueuedInput(input)
                }
                iconButton("trash", label: ThreadQueueHoldL10n.remove(locale), disabled: !controls.canRemove || viewModel.isMachineOffline, destructive: true) {
                    Task { _ = await viewModel.cancelHostQueuedInput(id: input.inputID) }
                }
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(palette.screen.color))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
    }

    private func localOutboxRow(entry: OutboxMessageEntry) -> some View {
        let busy = viewModel.inFlightOutboxIDs.contains(entry.id)
        let isEditing = viewModel.editingQueuedEntry?.id == entry.id
        let isSending = entry.status == .sending
        let failedReason: String? = {
            if case .failed(let message) = entry.status {
                let trimmed = message.trimmingCharacters(in: .whitespacesAndNewlines)
                return trimmed.isEmpty ? ThreadQueueHoldL10n.failedToSend(locale) : trimmed
            }
            return nil
        }()
        return HStack(alignment: .center, spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                if let quote = entry.quotedText.quote { GoatQueuedQuoteView(quote: quote) }
                Text(entry.quotedText.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? ThreadQueueHoldL10n.queuedAttachment(locale) : ThreadUserMessageText.plain(entry.quotedText.body))
                    .font(.system(size: 14))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(2)
                if let failedReason {
                    Text(failedReason)
                        .font(.caption2)
                        .foregroundStyle(palette.danger.color)
                        .lineLimit(2)
                } else {
                    Text(QueuedMessagePresentation.waitReasonText(for: entry.waitReason, machine: viewModel.openMachineName, locale: locale)
                        ?? ThreadDetailCopy.pending(locale))
                        .font(.caption2)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            HStack(spacing: 2) {
                if failedReason != nil || QueuedMessagePresentation.offersRetry(for: entry.waitReason) {
                    iconButton("arrow.clockwise", label: ThreadQueueHoldL10n.retry(locale), disabled: busy || isSending) {
                        Task { await viewModel.retryOutboxEntry(id: entry.id) }
                    }
                }
                iconButton("pencil", label: ThreadQueueHoldL10n.edit(locale), disabled: busy || isEditing || isSending || viewModel.editingQueuedEntry != nil) {
                    if !entry.attachments.isEmpty || failedReason != nil {
                        Task { _ = await viewModel.editPendingOutboxEntry(id: entry.id) }
                    } else {
                        viewModel.beginEditingQueuedMessage(entry)
                    }
                }
                iconButton("trash", label: ThreadQueueHoldL10n.remove(locale), disabled: busy, destructive: true) {
                    Task { await viewModel.cancelOutboxEntry(id: entry.id) }
                }
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(palette.screen.color))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
    }

    private func iconButton(
        _ symbol: String,
        label: String,
        disabled: Bool,
        destructive: Bool = false,
        action: @escaping () -> Void
    ) -> some View {
        Button {
            haptics?.selectionTick()
            action()
        } label: {
            Image(systemName: symbol)
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(destructive ? palette.danger.color : palette.foreground.color)
                .frame(width: 32, height: 32)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .opacity(disabled ? 0.35 : 1)
        .accessibilityLabel(label)
    }
}

/// Held-turn notice with confirmation to call `stopHeldTurn` (`stop_held_turn`, S2-10).
struct ThreadHeldTurnStopBannerView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }
    @Bindable var viewModel: ThreadDetailViewModel
    @State private var confirmStop = false

    var body: some View {
        if let nativeTurnID = viewModel.heldNativeTurnID, !nativeTurnID.isEmpty {
            HStack(spacing: 10) {
                Image(systemName: "pause.circle")
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.warning.color)
                Text(GoatL10n.sourceText("Waiting on an active Codex turn", locale: locale))
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.foreground.color)
                Spacer(minLength: 8)
                Button(GoatL10n.sourceText("Stop that turn", locale: locale)) {
                    confirmStop = true
                }
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(palette.danger.color)
                .disabled(viewModel.isStoppingRun)
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(ThreadRNFeedStyle.cardAlt(for: palette).color))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
            .padding(.horizontal, 16)
            .padding(.bottom, 8)
            .threadFeedTapExcluded()
            .alert(GoatL10n.sourceText("Stop held Codex turn?", locale: locale), isPresented: $confirmStop) {
                Button(GoatL10n.sourceText("Stop that turn", locale: locale), role: .destructive) {
                    Task { _ = await viewModel.stopHeldTurn(nativeTurnID: nativeTurnID) }
                }
                Button(GoatL10n.sourceText("Keep waiting", locale: locale), role: .cancel) {}
            } message: {
                Text(GoatL10n.sourceText("Your queued message starts once the held turn ends.", locale: locale))
            }
        }
    }
}
