import Foundation

extension GoatBotFullViewModel {
    /// Pasted images join the message as picked photos do, under the same count and size limits
    /// (RN `GoatBotComposer.tsx:365-371`). A chat that takes no messages or no files drops them.
    @discardableResult
    func stagePastedImages(_ payloads: [ComposerPastedImagePayload]) -> Int {
        guard chatCanSend, bot?.acceptsAttachments == true else { return 0 }
        let before = attachments.count
        for payload in payloads.prefix(ComposerClipboardPastePolicy.maxImagesPerPaste) where !payload.wasOversized && !payload.data.isEmpty {
            let fileExtension = payload.fileExtension.isEmpty ? "png" : payload.fileExtension.lowercased()
            stageData(
                payload.data,
                fileName: "pasted-image-\(UUID().uuidString.prefix(8)).\(fileExtension)",
                mimeType: payload.mimeType,
                failureTitle: GoatBotChatCopy.attachFailed
            )
        }
        let oversized = payloads.filter(\.wasOversized).count
        if oversized > 0 {
            reportAttachmentFailure(
                title: GoatBotChatCopy.attachFailed,
                message: ComposerClipboardPastePolicy.oversizedErrorMessage(count: oversized)
            )
        }
        return attachments.count - before
    }

    /// Sends a live visual's prompt to this chat as a message, leaving the draft alone (RN `GoatBotTimelineRow.tsx:136-160`).
    var liveHtmlSendPrompt: LiveHtmlSendPromptAction? {
        guard chatCanSend, let chatID, let followUp = genUiActions.followUp else { return nil }
        return LiveHtmlSendPromptAction(scope: "bot:\(chatID):\(generation)", send: followUp)
    }
}
