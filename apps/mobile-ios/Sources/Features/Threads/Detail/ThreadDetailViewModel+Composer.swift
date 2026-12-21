import Foundation
import SwiftUI

/// Composer-facing state of the thread view model: follow-up, trailing control, placeholder and resume.
extension ThreadDetailViewModel {
    public var isMultilineDraft: Bool {
        draftText.contains("\n") || draftText.count > 44
    }

    public var composerCornerRadius: CGFloat {
        isMultilineDraft ? GoatTokens.Radius.composerMultiline : GoatTokens.Radius.composerCompact
    }

    /// An approval in the feed still waits for a decision (RN `activePendingApproval`).
    public var hasOpenApproval: Bool {
        messages.contains { $0.inlineApproval != nil && $0.inlineApproval?.resolutionLabel == nil }
    }

    /// A question in the feed still waits for an answer (RN pending user-input request).
    public var hasOpenUserInputRequest: Bool {
        messages.contains { $0.askRequest != nil && $0.askRequest?.answeredText == nil }
    }

    /// RN `ThreadDetailScreen.tsx:1978-1982`: steer is forced while an approval is open and no question waits.
    public var effectiveFollowUp: ComposerFollowUpBehavior {
        ComposerFollowUpBehavior.resolve(
            preference: preferences.followUpBehavior,
            approvalOpen: hasOpenApproval,
            userInputRequestOpen: hasOpenUserInputRequest
        )
    }

    public var trailingControlInput: ComposerTrailingControlInput {
        ComposerTrailingControlInput(
            draftIsEmpty: draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && stagedAttachments.isEmpty,
            isStopping: isStoppingRun,
            run: runState,
            followUp: effectiveFollowUp,
            isEditingQueuedMessage: editingQueuedEntry != nil,
            isLocalCommand: ComposerLocalCommand.isLocal(draftText),
            deliveryDeferred: ComposerSendPresentation.deliveryDeferred(
                phase: connection.phase,
                queueCount: runState.queueCount,
                attachmentUploading: isStagingAttachments,
                isDraft: false,
                isRemoteMachineTarget: ThreadFloatingControlLogic.isRemoteMachineThread(threadID)
            )
        )
    }

    public var trailingControl: ComposerTrailingControl {
        ComposerTrailingControl.resolve(trailingControlInput)
    }

    /// RN `ThreadDetailScreen.tsx:1939-1944`.
    public var composerPlaceholder: String {
        guard hasOpenApproval else { return ComposerPlaceholder.resolve(pendingApprovalSupportsFeedback: nil) }
        let supportsFeedback: Bool
        if case .loaded(let detail) = loadState {
            supportsFeedback = detail.pendingApprovalSupportsFeedback ?? false
        } else {
            supportsFeedback = false
        }
        return ComposerPlaceholder.resolve(pendingApprovalSupportsFeedback: supportsFeedback)
    }

    /// RN `resumeThread` + failure alert title `Could not resume thread` (`ThreadRouteScreen.tsx:806-827`).
    public func resumeThread() async {
        guard !isResuming else { return }
        isResuming = true
        resumeFailureTitle = nil
        defer { isResuming = false }
        let requested = beginSnapshotRequest()
        do {
            let detail = try await client.resumeThread(threadID: threadID)
            applyLoadedDetail(detail, requestedAt: requested)
        } catch {
            resumeFailureTitle = "Could not resume thread"
            sendErrorMessage = error.localizedDescription
        }
    }

    public func dismissResumeFailure() {
        resumeFailureTitle = nil
    }
}

/// Local composer commands the send path treats as Send (RN `composerLocalCommand.ts:15-16`).
public enum ComposerLocalCommand {
    public static func isLocal(_ draft: String) -> Bool {
        // The same parser the send path uses (RN sideChatCommand.ts:5-8): case-insensitive, any whitespace.
        ComposerSideChatCommand.parse(draft) != nil
    }
}

