import Foundation
import SwiftUI

/// Composer-facing state of the thread view model: follow-up, trailing control, placeholder and resume.
extension ThreadDetailViewModel {
    public var isMultilineDraft: Bool {
        composerText.contains("\n") || composerText.count > 44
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
            // A thread that queues follow-ups wins over the app's preference (RN use-thread-composer-state.ts:817-819).
            preference: turnControl.control.followUpMode == .followup ? .queue : preferences.followUpBehavior,
            approvalOpen: hasOpenApproval,
            userInputRequestOpen: hasOpenUserInputRequest
        )
    }

    public var trailingControlInput: ComposerTrailingControlInput {
        ComposerTrailingControlInput(
            draftIsEmpty: draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && attachmentSlotsInUse == 0 && composerSecretChips.isEmpty,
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
            ),
            collectsFollowUps: turnControl.control.followUpMode == .collect && !hasOpenApproval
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
            supportsFeedback = detail.pendingApprovalSupportsFeedback
                ?? ThreadPendingRequests.approvals(in: messages).first?.supportsFeedback ?? false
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
            let detail = try await client.resumeThread(threadID: actionThreadID)
            applyLoadedDetail(detail, requestedAt: requested)
        } catch {
            resumeFailureTitle = GoatL10n.sourceText("Could not resume thread")
            sendErrorMessage = error.localizedDescription
        }
    }

    public func dismissResumeFailure() {
        resumeFailureTitle = nil
    }

    /// Canonical logical environment ID for composer catalog RPCs (`rescanGlobalSkills`, `list_desktop_apps`,
    /// `computer_use_permissions`, `HostFrame::Providers` lookup, and `prompt_suggestion`).
    /// Prefers parsed `goat2-remote:<node>:<id>` node ID over hub transport scope (`C-Gate P1-1`).
    public var resolvedComposerEnvironmentID: String {
        let parsed = ComposerRemoteThreadIDParser.parse(threadID)
        if let remoteNode = parsed.remoteNodeID, !remoteNode.isEmpty {
            return remoteNode
        }
        if let explicit = machineID?.trimmingCharacters(in: .whitespacesAndNewlines), !explicit.isEmpty {
            return explicit
        }
        if case .loaded(let detail) = loadState {
            let loaded = detail.summary.machineID.trimmingCharacters(in: .whitespacesAndNewlines)
            if !loaded.isEmpty { return loaded }
        }
        if let scoped = parsed.scopedEnvironmentID, !scoped.isEmpty {
            return scoped
        }
        return "default"
    }

    public var resolvedWorkspaceRoot: String? {
        if case .loaded(let detail) = loadState {
            let root = detail.workspaceRoot ?? detail.summary.projectWorkspaceRoot
            if let root, !root.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                return root
            }
        }
        return nil
    }

    public var resolvedThreadProviderDriver: String? {
        if case .loaded(let detail) = loadState {
            if let driver = detail.summary.providerID?.trimmingCharacters(in: .whitespacesAndNewlines), !driver.isEmpty {
                return driver
            }
        }
        return nil
    }

    /// Stages one or more clipboard-pasted images into the app staging directory (`W5-P1-2` / `S2-P2-6`),
    /// enforcing `ComposerAttachmentMenuModel.remainingSlots` and per-image size bounds.
    @discardableResult
    public func stagePastedImages(
        _ payloads: [ComposerPastedImagePayload],
        stagingDirectory: URL? = nil
    ) -> Int {
        let oversizedCount = payloads.filter {
            $0.wasOversized || $0.data.count > ComposerClipboardPastePolicy.maxImageBytes
        }.count
        let validPayloads = payloads.filter {
            !$0.wasOversized && !$0.data.isEmpty && $0.data.count <= ComposerClipboardPastePolicy.maxImageBytes
        }
        guard !validPayloads.isEmpty else {
            if oversizedCount > 0 {
                sendErrorMessage = ComposerClipboardPastePolicy.oversizedErrorMessage(count: oversizedCount)
            }
            return 0
        }
        let remaining = ComposerAttachmentMenuModel.remainingSlots(staged: attachmentSlotsInUse)
        guard remaining > 0 else {
            sendErrorMessage = ComposerAttachmentMenuModel.attachmentLimitMessage()
            return 0
        }
        let allowed = Array(validPayloads.prefix(min(remaining, ComposerClipboardPastePolicy.maxImagesPerPaste)))
        let targetDir = stagingDirectory ?? Self.defaultAppStagingRootURL()
        let fileManager = FileManager.default
        do {
            try fileManager.createDirectory(at: targetDir, withIntermediateDirectories: true)
        } catch {
            sendErrorMessage = GoatL10n.sourceText("Could not prepare attachment staging folder: \(error.localizedDescription)")
            return 0
        }

        var stagedCount = 0
        for payload in allowed {
            let ext = payload.fileExtension.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                ? "png"
                : payload.fileExtension.lowercased()
            let fileName = "pasted-image-\(UUID().uuidString.prefix(8)).\(ext)"
            let stagedURL = targetDir.appendingPathComponent(fileName)
            do {
                try payload.data.write(to: stagedURL, options: .atomic)
                let itemID = "att-\(stagedURL.lastPathComponent)"
                let item = ComposerAttachmentItem(
                    id: itemID,
                    fileName: fileName,
                    mimeType: payload.mimeType,
                    sizeLabel: StorageCacheBreakdown.formatBytes(Int64(payload.data.count)),
                    localURI: stagedURL.absoluteString
                )
                ownedStagedFileURLsByID[itemID] = stagedURL
                addStagedAttachment(item)
                stagedCount += 1
            } catch {
                sendErrorMessage = GoatL10n.sourceText("Could not stage pasted image: \(error.localizedDescription)")
            }
        }
        if oversizedCount > 0 {
            sendErrorMessage = ComposerClipboardPastePolicy.oversizedErrorMessage(count: oversizedCount)
        }
        return stagedCount
    }

    public func requestKeyboardDismissal() {
        keyboardDismissRequests &+= 1
    }

    /// A feed tap (RN `collapseComposer`, `ThreadDetailScreen.tsx:1368-1371`): blurs the composer editor only.
    public func requestComposerBlur() {
        composerBlurRequests &+= 1
    }

    /// RN `composerSlotHidden` (`ThreadDetailScreen.tsx:944-947`): a question without a pending approval hides the composer.
    /// Find takes its place too.
    public var isComposerSlotHidden: Bool {
        isFindOpen || ThreadComposerSlot.isHidden(messages: messages)
    }
}

/// Clipboard image payload extracted from `UIPasteboard.general` on paste (`W5-P1-2` / `S2-P2-6`).
public struct ComposerPastedImagePayload: Sendable, Equatable {
    public let data: Data
    public let mimeType: String
    public let fileExtension: String
    public let wasOversized: Bool

    public init(data: Data, mimeType: String, fileExtension: String, wasOversized: Bool = false) {
        self.data = data
        self.mimeType = mimeType
        self.fileExtension = fileExtension
        self.wasOversized = wasOversized
    }
}

/// Pure policy deciding when `UITextView.paste(_:)` intercepts clipboard images vs delegating to text paste.
public enum ComposerClipboardPastePolicy {
    public static let maxImagesPerPaste = 8
    public static let maxImageBytes = 20 * 1024 * 1024

    public static func shouldInterceptImagePaste(hasImages: Bool, hasPlainText: Bool) -> Bool {
        hasImages && !hasPlainText
    }

    public static func oversizedErrorMessage(count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        count > 1
            ? GoatL10n.sourceText("\(count) pasted images exceeded the 20 MB limit and were skipped.", locale: locale)
            : GoatL10n.sourceText("Pasted image exceeds the 20 MB limit.", locale: locale)
    }
}

/// Local composer commands the send path treats as Send (RN `composerLocalCommand.ts:15-16`).
public enum ComposerLocalCommand {
    public static func isLocal(_ draft: String) -> Bool {
        // The same parser the send path uses (RN sideChatCommand.ts:5-8): case-insensitive, any whitespace.
        ComposerSideChatCommand.parse(draft) != nil
    }
}
