import SwiftUI

/// Compact, expandable queued-messages strip rendered in Thread Detail above the composer (S2-10).
/// Host-queued inputs (`hostQueuedInputs`) expose Steer now / Move up / Move down wired to
/// `promoteQueuedToSteer` and `reorderQueuedMessages`; local offline outbox entries expose Edit / Remove.
struct ThreadQueueStripView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Bindable var viewModel: ThreadDetailViewModel
    @State private var isExpanded = false

    private var totalQueuedCount: Int {
        viewModel.hostQueuedInputs.count + viewModel.outboxEntries.count
    }

    var body: some View {
        let hostQueued = viewModel.hostQueuedInputs
        let localOutbox = viewModel.outboxEntries
        if totalQueuedCount > 0 {
            VStack(alignment: .leading, spacing: 8) {
                Button {
                    haptics?.selectionTick()
                    withAnimation(.snappy(duration: 0.18)) { isExpanded.toggle() }
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "list.number")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(palette.foregroundMuted.color)
                        Text(totalQueuedCount == 1 ? "1 queued message" : "\(totalQueuedCount) queued messages")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(palette.foreground.color)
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
                .accessibilityLabel(totalQueuedCount == 1 ? "1 queued message" : "\(totalQueuedCount) queued messages")

                if isExpanded {
                    VStack(spacing: 6) {
                        ForEach(Array(hostQueued.enumerated()), id: \.element.id) { index, input in
                            hostQueuedRow(input: input, index: index, count: hostQueued.count)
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

    private func hostQueuedRow(input: ThreadQueuedInputSummary, index: Int, count: Int) -> some View {
        let isEditing = viewModel.editingQueuedEntry?.id == input.inputID
        let controls = ThreadQueueControlLogic.rowControls(
            index: index,
            count: count,
            busy: viewModel.isQueueMutating || viewModel.inFlightOutboxIDs.contains(input.inputID),
            isEditing: isEditing,
            canReorder: viewModel.canUseThreadOpsControl && count > 1 && !viewModel.isMachineOffline,
            canPromoteToSteer: viewModel.canUseThreadOpsControl && !viewModel.isMachineOffline
        )
        return HStack(alignment: .center, spacing: 8) {
            Text(input.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "Queued message" : input.text)
                .font(.system(size: 14))
                .foregroundStyle(palette.foreground.color)
                .lineLimit(2)
                .frame(maxWidth: .infinity, alignment: .leading)

            HStack(spacing: 2) {
                if controls.canPromoteToSteer {
                    iconButton("arrow.turn.left.up", label: "Steer now", disabled: false) {
                        Task { _ = await viewModel.promoteQueuedMessageToSteer(id: input.inputID) }
                    }
                }
                if count > 1 {
                    iconButton("chevron.up", label: "Move queued message up", disabled: !controls.canMoveUp) {
                        Task { _ = await viewModel.moveQueuedMessageUp(id: input.inputID) }
                    }
                    iconButton("chevron.down", label: "Move queued message down", disabled: !controls.canMoveDown) {
                        Task { _ = await viewModel.moveQueuedMessageDown(id: input.inputID) }
                    }
                }
                iconButton("pencil", label: "Edit queued message", disabled: !controls.canEdit || viewModel.isMachineOffline) {
                    viewModel.beginEditingHostQueuedInput(input)
                }
                iconButton("trash", label: "Remove queued message", disabled: !controls.canRemove || viewModel.isMachineOffline, destructive: true) {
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
                return trimmed.isEmpty ? "Failed to send" : trimmed
            }
            return nil
        }()
        return HStack(alignment: .center, spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(entry.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "Queued attachment" : entry.text)
                    .font(.system(size: 14))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(2)
                if let failedReason {
                    Text(failedReason)
                        .font(.caption2)
                        .foregroundStyle(palette.danger.color)
                        .lineLimit(2)
                } else {
                    Text("Waiting in outbox")
                        .font(.caption2)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            HStack(spacing: 2) {
                if failedReason != nil {
                    iconButton("arrow.clockwise", label: "Retry queued message", disabled: busy || isSending) {
                        Task { await viewModel.retryOutboxEntry(id: entry.id) }
                    }
                }
                iconButton("pencil", label: "Edit queued message", disabled: busy || isEditing || isSending || viewModel.editingQueuedEntry != nil) {
                    if !entry.attachments.isEmpty || failedReason != nil {
                        Task { _ = await viewModel.editPendingOutboxEntry(id: entry.id) }
                    } else {
                        viewModel.beginEditingQueuedMessage(entry)
                    }
                }
                iconButton("trash", label: "Remove queued message", disabled: busy, destructive: true) {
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

/// Undo banner shown right after a checkpoint revert when `undoAvailable == true` (S2-10).
struct ThreadCheckpointRevertUndoBannerView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: ThreadDetailViewModel

    var body: some View {
        if viewModel.canUndoLastCheckpointRevert {
            HStack(spacing: 10) {
                Image(systemName: "arrow.uturn.backward")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(palette.foregroundMuted.color)
                Text("Checkpoint reverted")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.foreground.color)
                Spacer(minLength: 8)
                Button("Undo") {
                    Task { _ = await viewModel.undoLastCheckpointRevert() }
                }
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
                .disabled(viewModel.isRevertingCheckpoint)
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(ThreadRNFeedStyle.cardAlt(for: palette).color))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
            .padding(.horizontal, 16)
            .padding(.bottom, 8)
            .threadFeedTapExcluded()
        }
    }
}

/// Held-turn notice with confirmation to call `stopHeldTurn` (`stop_held_turn`, S2-10).
struct ThreadHeldTurnStopBannerView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: ThreadDetailViewModel
    @State private var confirmStop = false

    var body: some View {
        if let nativeTurnID = viewModel.heldNativeTurnID, !nativeTurnID.isEmpty {
            HStack(spacing: 10) {
                Image(systemName: "pause.circle")
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.warning.color)
                Text("Waiting on an active Codex turn")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.foreground.color)
                Spacer(minLength: 8)
                Button("Stop that turn") {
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
            .alert("Stop held Codex turn?", isPresented: $confirmStop) {
                Button("Stop that turn", role: .destructive) {
                    Task { _ = await viewModel.stopHeldTurn(nativeTurnID: nativeTurnID) }
                }
                Button("Keep waiting", role: .cancel) {}
            } message: {
                Text("Your queued message starts once the held turn ends.")
            }
        }
    }
}

/// Confirmation sheet for reverting the thread workspace to an earlier checkpoint (`revert_checkpoint`, S2-10).
/// Displays failures inline inside the sheet so errors are never hidden behind the sheet presentation (P1-8).
struct ThreadCheckpointRevertSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable var viewModel: ThreadDetailViewModel
    @State private var turnText = ""
    @State private var restoreFiles = true

    private var parsedTurn: Int? {
        let trimmed = turnText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        guard let value = Int(trimmed), value >= 0 else { return nil }
        return value
    }

    private var isTurnInputInvalid: Bool {
        let trimmed = turnText.trimmingCharacters(in: .whitespacesAndNewlines)
        return !trimmed.isEmpty && parsedTurn == nil
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("Latest checkpoint (leave blank)", text: $turnText)
                        #if os(iOS)
                        .keyboardType(.numberPad)
                        #endif
                    Toggle("Restore workspace files", isOn: $restoreFiles)
                } footer: {
                    Text("Reverts the conversation checkpoint and optionally restores workspace files. You can undo immediately after.")
                }

                if let errorMessage = viewModel.lastCheckpointRevertError, !errorMessage.isEmpty {
                    Section {
                        Text(errorMessage)
                            .font(.subheadline)
                            .foregroundStyle(palette.danger.color)
                    }
                }

                Section {
                    Button(role: .destructive) {
                        Task {
                            let result = await viewModel.revertCheckpoint(
                                turn: parsedTurn,
                                restoreFiles: restoreFiles,
                                undo: false
                            )
                            if result != nil { dismiss() }
                        }
                    } label: {
                        Text(viewModel.isRevertingCheckpoint ? "Reverting…" : "Revert checkpoint")
                            .frame(maxWidth: .infinity, alignment: .center)
                    }
                    .disabled(viewModel.isRevertingCheckpoint || isTurnInputInvalid)
                }
            }
            .navigationTitle("Revert checkpoint")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") {
                        viewModel.lastCheckpointRevertError = nil
                        dismiss()
                    }
                }
            }
            .onAppear {
                viewModel.lastCheckpointRevertError = nil
            }
        }
        .background(palette.screen.color.ignoresSafeArea())
    }
}
