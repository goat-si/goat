import Foundation

/// The chat a file was picked in, and what that chat's computer takes.
struct GoatBotAttachmentHome {
    let chat: String
    let maxUploadBytes: Int?
}

/// Which chat each unsent file belongs to, while the screen shows another one. A file that is still being copied or made
/// smaller when the chat changes goes to its own chat.
@MainActor
final class GoatBotAttachmentHomes {
    /// The files of the chats that are not open. The route hands over the app's store, which outlives the screen.
    var store = BotChatTabSelectionStore()
    fileprivate var byGeneration: [Int: GoatBotAttachmentHome] = [:]
    fileprivate var beingFitted: [String: Int] = [:]
}

extension GoatBotFullViewModel {
    /// The open chat. Empty before there is one.
    var openAttachmentHome: GoatBotAttachmentHome { GoatBotAttachmentHome(chat: chatDraftKey ?? "", maxUploadBytes: bot?.maxUploadBytes) }

    /// The chat that was open in this generation. Nil when nothing can be kept for it.
    func attachmentHome(of picked: Int?) -> GoatBotAttachmentHome? {
        guard let picked, picked != generation else { return openAttachmentHome }
        return attachmentHomes.byGeneration[picked]
    }

    func isOpen(_ home: GoatBotAttachmentHome) -> Bool { home.chat == chatDraftKey ?? "" }

    /// Photos and videos of this chat that are still being copied.
    var pendingAttachmentImports: [ComposerAttachmentImports.Item] {
        attachmentImports.items.filter { $0.home == chatDraftKey ?? "" }
    }

    /// Photos and videos that belong to the draft but cannot be sent yet.
    var attachmentsBeingPrepared: Int { attachmentsBeingFitted + pendingAttachmentImports.count }

    var attachmentSlotsInUse: Int { attachments.count + attachmentsBeingPrepared }

    /// Before the bot or the chat changes: the files stay with the chat they were picked in.
    func putAttachmentsAside() {
        guard attachmentHomes.byGeneration[generation] == nil, let chat = chatDraftKey else { return }
        attachmentHomes.byGeneration[generation] = openAttachmentHome
        attachmentHomes.store.keep(attachments, for: chat)
        attachments = []
        attachmentHomes.beingFitted[chat] = attachmentsBeingFitted
        attachmentsBeingFitted = 0
    }

    /// After the change: the files that were picked in this chat before.
    func bringAttachmentsBack() {
        discardStagedAttachments()
        attachmentsBeingFitted = 0
        guard let chat = chatDraftKey else { return }
        attachments = attachmentHomes.store.takeAttachments(for: chat)
        attachmentsBeingFitted = attachmentHomes.beingFitted.removeValue(forKey: chat) ?? 0
    }

    func fittingStarted(in home: GoatBotAttachmentHome) {
        if isOpen(home) { attachmentsBeingFitted += 1 } else { attachmentHomes.beingFitted[home.chat, default: 0] += 1 }
    }

    func fittingEnded(in home: GoatBotAttachmentHome) {
        if isOpen(home) {
            attachmentsBeingFitted = max(0, attachmentsBeingFitted - 1)
        } else if let count = attachmentHomes.beingFitted[home.chat] {
            attachmentHomes.beingFitted[home.chat] = max(0, count - 1)
        }
    }

    /// Adds a file to the draft of its chat.
    func add(_ item: ComposerAttachmentItem, to home: GoatBotAttachmentHome) {
        if isOpen(home) {
            attachments.append(item)
        } else if !home.chat.isEmpty {
            attachmentHomes.store.keep([item], for: home.chat)
        } else if let url = URL(string: item.localURI) {
            try? FileManager.default.removeItem(at: url)
        }
    }

    /// Takes what the photo picker handed over. Send waits from here on until each file is in the draft, has failed or was
    /// removed. The files belong to the open chat, also when another one is shown before they arrive.
    @discardableResult
    func importPickedFiles(_ files: [ComposerPickedFile]) -> Task<Void, Never>? {
        guard !files.isEmpty else { return nil }
        let opened = generation
        return attachmentImports.start(files, home: openAttachmentHome.chat) { [self] result in
            switch result {
            case .success(let url):
                stageFiles([url], expectedGeneration: opened)
            case .failure(let error):
                guard let home = attachmentHome(of: opened), isOpen(home) else { return }
                reportAttachmentFailure(title: GoatBotChatCopy.attachFailed, message: error.localizedDescription)
            }
        }
    }
}
