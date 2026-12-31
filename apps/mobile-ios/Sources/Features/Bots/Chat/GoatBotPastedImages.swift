import Foundation

extension GoatBotFullViewModel {
    private func pasteDestination() -> GoatBotAttachmentHome? {
        if parity.live.attachmentRelayUnavailable {
            reportAttachmentFailure(title: GoatBotChatCopy.attachFailed, message: GoatBotChatCopy.attachmentRelayUnavailable)
            return nil
        }
        guard chatCanSend, bot?.acceptsAttachments == true, queuedEdit == nil else { return nil }
        return openAttachmentHome
    }

    func beginImagePaste(count: Int) -> ComposerImagePasteHandler? {
        guard count > 0, let home = pasteDestination() else { return nil }
        let id = UUID()
        unsentFiles[home.chat].clipboardReads[id] = min(count, ComposerClipboardPastePolicy.maxImagesPerPaste)
        return { [self] payloads in
            // Removing a computer also drops its pending files.
            guard unsentFiles[home.chat].clipboardReads.removeValue(forKey: id) != nil else { return }
            stagePastedImages(payloads, in: home)
        }
    }

    @discardableResult
    func stagePastedImages(_ payloads: [ComposerPastedImagePayload], in destination: GoatBotAttachmentHome? = nil) -> Int {
        guard let home = destination ?? pasteDestination() else { return 0 }
        let before = unsentFiles[home.chat].attachments.count
        for payload in payloads.prefix(ComposerClipboardPastePolicy.maxImagesPerPaste) where !payload.wasOversized && !payload.data.isEmpty {
            let fileExtension = payload.fileExtension.isEmpty ? "png" : payload.fileExtension.lowercased()
            stageData(
                payload.data,
                fileName: "pasted-image-\(UUID().uuidString.prefix(8)).\(fileExtension)",
                mimeType: payload.mimeType,
                failureTitle: GoatBotChatCopy.attachFailed,
                in: home
            )
        }
        let oversized = payloads.filter(\.wasOversized).count
        if oversized > 0 {
            unsentFiles[home.chat].alert = GoatBotAlertMessage(
                title: GoatBotChatCopy.attachFailed,
                message: ComposerClipboardPastePolicy.oversizedErrorMessage(count: oversized)
            )
        }
        return unsentFiles[home.chat].attachments.count - before
    }

    /// Sends a live visual's prompt to this chat as a message, leaving the draft alone (RN `GoatBotTimelineRow.tsx:136-160`).
    var liveHtmlSendPrompt: LiveHtmlSendPromptAction? {
        guard chatCanSend, let chatID, let followUp = genUiActions.followUp else { return nil }
        return LiveHtmlSendPromptAction(scope: "bot:\(chatID):\(generation)", send: followUp)
    }
}
