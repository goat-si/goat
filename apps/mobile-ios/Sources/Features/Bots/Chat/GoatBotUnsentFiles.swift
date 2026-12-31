import Foundation
import Observation

/// The chat a file was picked in, and what that chat's computer takes.
struct GoatBotAttachmentHome {
    let chat: String
    let maxUploadBytes: Int?
    let machineID: String
    let pairing: UUID?
}

/// The files of the messages people have not sent yet, by chat. They outlive the bot's screen, as the words do, until the app ends.
/// A file that is still being copied or made smaller counts here too, so a chat that is opened again waits for it.
@MainActor
@Observable
final class GoatBotUnsentFiles {
    struct Chat {
        var attachments: [ComposerAttachmentItem] = []
        /// Photos being made small enough to send.
        var beingFitted = 0
        var clipboardReads: [UUID: Int] = [:]
        var preparing: Int { beingFitted + clipboardReads.values.reduce(0, +) }
        /// Why a file did not make it, shown when the person looks at this chat.
        var alert: GoatBotAlertMessage?
    }

    static let shared = GoatBotUnsentFiles()

    private var chats: [String: Chat] = [:]
    @ObservationIgnored private var pairings: [String: UUID] = [:]

    func home(chat: String, machineID: String, maxUploadBytes: Int?) -> GoatBotAttachmentHome {
        GoatBotAttachmentHome(chat: chat, maxUploadBytes: maxUploadBytes, machineID: machineID, pairing: pairings[machineID])
    }

    func isCurrent(_ home: GoatBotAttachmentHome) -> Bool { pairings[home.machineID] == home.pairing }

    func remainingSlots(in home: GoatBotAttachmentHome) -> Int {
        let files = self[home.chat]
        let pending = imports.items.count { $0.home == home.chat }
        return max(0, GoatBotAttachmentLimits.maxCount - files.attachments.count - files.preparing - pending)
    }

    /// Photos and videos the picker handed over that are still being copied, of every chat.
    let imports = ComposerAttachmentImports()

    subscript(chat: String) -> Chat {
        get { chats[chat] ?? Chat() }
        set { chats[chat] = newValue.attachments.isEmpty && newValue.preparing == 0 && newValue.alert == nil ? nil : newValue }
    }

    /// The computer was removed from this phone.
    func removeAll(machineID: String) {
        pairings[machineID] = UUID()
        let prefix = GoatBotFullViewModel.chatKeyPrefix(machineID: machineID)
        for item in imports.items where item.home.hasPrefix(prefix) { imports.cancel(item.id) }
        for (chat, files) in chats where chat.hasPrefix(prefix) {
            chats[chat] = nil
            for file in files.attachments { if let url = URL(string: file.localURI) { try? FileManager.default.removeItem(at: url) } }
        }
    }
}

extension GoatBotFullViewModel {
    /// The open chat. Empty before there is one.
    var openAttachmentHome: GoatBotAttachmentHome {
        unsentFiles.home(chat: chatDraftKey ?? "", machineID: bot?.machineID ?? "", maxUploadBytes: bot?.maxUploadBytes)
    }

    public internal(set) var attachments: [ComposerAttachmentItem] {
        get { unsentFiles[openAttachmentHome.chat].attachments }
        set { unsentFiles[openAttachmentHome.chat].attachments = newValue }
    }

    /// Photos being made small enough to send. They are part of the draft.
    var attachmentsBeingFitted: Int {
        get { unsentFiles[openAttachmentHome.chat].beingFitted }
        set { unsentFiles[openAttachmentHome.chat].beingFitted = newValue }
    }

    public internal(set) var attachmentAlert: GoatBotAlertMessage? {
        get { unsentFiles[openAttachmentHome.chat].alert }
        set { unsentFiles[openAttachmentHome.chat].alert = newValue }
    }

    /// Photos and videos of this chat that are still being copied.
    var pendingAttachmentImports: [ComposerAttachmentImports.Item] {
        let chat = openAttachmentHome.chat
        return unsentFiles.imports.items.filter { $0.home == chat }
    }

    /// Photos and videos that belong to the draft but cannot be sent yet.
    var attachmentsBeingPrepared: Int { unsentFiles[openAttachmentHome.chat].preparing + pendingAttachmentImports.count }

    var attachmentSlotsInUse: Int { attachments.count + attachmentsBeingPrepared }

    /// Before the bot or the chat changes, so a pick that began under this generation still finds its chat.
    func rememberAttachmentHome() {
        guard attachmentHomes[generation] == nil, chatDraftKey != nil else { return }
        attachmentHomes[generation] = openAttachmentHome
    }

    /// The chat that was open in this generation. Nil when there was none.
    func attachmentHome(of picked: Int?) -> GoatBotAttachmentHome? {
        guard let picked else { return openAttachmentHome }
        guard let home = attachmentHomes[picked] ?? (picked == generation ? openAttachmentHome : nil),
              unsentFiles.isCurrent(home) else { return nil }
        return home
    }

    /// Takes what the photo picker handed over. Send waits from here on until each file is in the draft, has failed or was
    /// removed. The files belong to the open chat, also when another chat or no bot is on screen before they arrive.
    @discardableResult
    func importPickedFiles(_ files: [ComposerPickedFile], expectedGeneration: Int? = nil) -> Task<Void, Never>? {
        guard !files.isEmpty, let home = attachmentHome(of: expectedGeneration) else { return nil }
        let available = unsentFiles.remainingSlots(in: home)
        if files.count > available {
            unsentFiles[home.chat].alert = GoatBotAlertMessage(
                title: GoatBotChatCopy.attachFailed, message: BotL10n.chatAttachmentLimit(GoatBotAttachmentLimits.maxCount, GoatL10n.activeLocale)
            )
        }
        guard available > 0 else { return nil }
        return unsentFiles.imports.start(Array(files.prefix(available)), home: home.chat) { [self] result, isWanted in
            switch result {
            case .success(let url): await stagePicked(url, in: home, isWanted: isWanted)
            case .failure(let error):
                unsentFiles[home.chat].alert = GoatBotAlertMessage(title: GoatBotChatCopy.attachFailed, message: error.localizedDescription)
            }
        }
    }
}
