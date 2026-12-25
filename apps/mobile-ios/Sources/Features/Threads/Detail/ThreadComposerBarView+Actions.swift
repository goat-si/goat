import SwiftUI

/// The send, stop-and-send, stop, resume and Live Voice controls at the trailing end of the composer capsule.
extension ThreadComposerBarView {
    /// While recording the send control becomes arrow.up "Stop and send": transcribe, then send
    /// (RN `ThreadComposer.tsx:1171-1177`, `controller.ts:420-437`).
    var stopAndSendButton: some View {
        let style = capsuleStyle
        return Button {
            Task {
                let transcript = await dictationStore.finish()
                guard ComposerDictationButtons.shouldSendAfterStop(
                    transcript: transcript,
                    phaseAfter: voice.state.phase,
                    canSend: viewModel.canSendDraft
                ) else { return }
                if await viewModel.sendDraft(action: .primary) { onMessageSent() }
            }
        } label: {
            actionCircle(
                fill: style.sendEnabledBackground,
                systemName: "arrow.up",
                symbolColor: style.sendEnabledForeground
            )
        }
        .buttonStyle(OpaqueComposerActionButtonStyle())
        .accessibilityLabel(GoatL10n.sourceText("Stop and send"))
    }

    func send(_ action: ComposerSendAction) {
        lastSendAction = action
        Task {
            // RN follows the end and closes the keyboard only after a send went out (ThreadDetailScreen.tsx:1295-1333).
            if await viewModel.sendDraft(action: action) { onMessageSent() }
        }
    }

    /// Stop, then Resume, then Send / Steer / Queue (RN `ThreadComposer.tsx:1049-1091`). While a turn runs the
    /// long-press menu offers the other follow-up (RN `SendActionButton.tsx:6-55`).
    @ViewBuilder
    var trailingActionButton: some View {
        let style = capsuleStyle
        switch viewModel.trailingControl {
        case .stop(let accessibilityLabel):
            Button {
                Task { await viewModel.stopActiveRun() }
            } label: {
                actionCircle(
                    fill: viewModel.isStoppingRun ? style.stopPendingBackground : style.stopBackground,
                    systemName: "stop.fill",
                    symbolColor: style.stopForeground
                )
            }
            .buttonStyle(OpaqueComposerActionButtonStyle())
            .disabled(viewModel.isStoppingRun)
            .accessibilityLabel(accessibilityLabel)
        case .resume:
            Button {
                Task { await viewModel.resumeThread() }
            } label: {
                actionCircle(
                    fill: viewModel.isResuming ? style.sendDisabledBackground : style.sendEnabledBackground,
                    systemName: "play",
                    symbolColor: viewModel.isResuming ? style.sendDisabledForeground : style.sendEnabledForeground
                )
            }
            .buttonStyle(OpaqueComposerActionButtonStyle())
            .disabled(viewModel.isResuming)
            .accessibilityLabel(ComposerTrailingControl.resumeAccessibilityLabel)
        case .send(let presentation):
            let loadedDetail: ThreadDetailSnapshot? = {
                if case .loaded(let detail) = viewModel.loadState { return detail }
                return nil
            }()
            let liveEntry = ThreadLiveVoiceEntryPolicy.resolve(
                threadID: viewModel.threadID,
                machineID: viewModel.machineID,
                loadedMachineID: loadedDetail?.summary.machineID,
                threadTitle: loadedDetail?.summary.title,
                draftText: viewModel.draftText,
                hasStagedAttachments: !viewModel.stagedAttachments.isEmpty,
                isEditingQueuedMessage: viewModel.editingQueuedEntry != nil,
                isThreadLoaded: isThreadLoaded,
                isSending: viewModel.isSending,
                isDictationBusy: voice.state.blocksSubmission || dictationStore.isBusy,
                connection: viewModel.connection,
                isMachineOffline: viewModel.isMachineOffline,
                isStagingAttachments: viewModel.isStagingAttachments,
                awaitingQuestionAnswer: viewModel.awaitingQuestionAnswer,
                isSessionActive: liveVoiceStore.isSessionActive,
                isOffered: !viewModel.isDemoMode
            )
            switch liveEntry {
            case .liveVoice(let target, let liveEnabled, let isSessionActive):
                ThreadLiveVoiceEntryButton(
                    enabled: liveEnabled,
                    isSessionActive: isSessionActive
                ) {
                    viewModel.requestComposerBlur()
                    viewModel.requestKeyboardDismissal()
                    liveVoiceStore.openOrResume(
                        target: target,
                        computerName: loadedDetail?.summary.machineName,
                        client: viewModel.client as? any GoatCoreLiveVoiceProviding,
                        presenterID: voiceRootHostID ?? voiceComposerID
                    )
                }
            case .standardSend:
                let enabled = viewModel.canSendDraft
                Button {
                    send(.primary)
                } label: {
                    actionCircle(
                        fill: enabled ? style.sendEnabledBackground : style.sendDisabledBackground,
                        systemName: presentation.icon.rawValue,
                        symbolColor: enabled ? style.sendEnabledForeground : style.sendDisabledForeground
                    )
                }
                .buttonStyle(OpaqueComposerActionButtonStyle())
                .disabled(!enabled)
                .accessibilityLabel(presentation.label)
                .accessibilityHint(presentation.offersFollowUpChoice && enabled ? (presentation.menuAccessibilityLabel ?? "") : "")
                .contextMenu {
                    if presentation.offersFollowUpChoice && enabled {
                        ForEach(presentation.longPressItems) { item in
                            Button {
                                send(.followUp(item.behavior))
                            } label: {
                                if item.isCurrent {
                                    Label(item.title, systemImage: "checkmark")
                                } else {
                                    Text(item.title)
                                }
                                Text(item.subtitle)
                            }
                        }
                    }
                }
            }
        }
    }

    private func actionCircle(fill: GoatHexColor, systemName: String, symbolColor: GoatHexColor) -> some View {
        ZStack {
            Circle()
                .fill(fill.color)
                .frame(width: ComposerCapsuleStyle.actionCircleSize, height: ComposerCapsuleStyle.actionCircleSize)
            Image(systemName: systemName)
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(symbolColor.color)
        }
        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
    }
}
