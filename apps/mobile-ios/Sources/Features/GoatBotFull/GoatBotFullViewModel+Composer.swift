import Foundation
#if canImport(UniformTypeIdentifiers)
import UniformTypeIdentifiers
#endif

/// The bot chat "+" menu items (GoatBotComposerMenu.tsx:36-60), in RN order.
public enum GoatBotComposerMenuItem: String, Sendable, Equatable, CaseIterable {
    case photoLibrary
    case takePhoto
    case chooseFiles
    case newRoutine
    case resetSession
    case resetBotMemory

    public var title: String {
        switch self {
        case .photoLibrary: return GoatBotChatCopy.photoLibrary
        case .takePhoto: return GoatBotChatCopy.takePhoto
        case .chooseFiles: return GoatBotChatCopy.chooseFiles
        case .newRoutine: return GoatBotRoutineCopy.newRoutine
        case .resetSession: return GoatBotChatCopy.resetSession
        case .resetBotMemory: return GoatBotChatCopy.resetBotMemory
        }
    }

    public var symbolName: String {
        switch self {
        case .photoLibrary: return "photo"
        case .takePhoto: return "camera"
        case .chooseFiles: return "folder"
        case .newRoutine: return "clock"
        case .resetSession: return "arrow.counterclockwise"
        case .resetBotMemory: return "trash"
        }
    }

    public var isDestructive: Bool { self == .resetBotMemory }
}

/// A titled alert the chat shows (RN Alert.alert / Dialog.alert).
public struct GoatBotAlertMessage: Identifiable, Sendable, Equatable {
    public let id: String
    public let title: String
    public let message: String

    public init(title: String, message: String) {
        self.id = "\(title)|\(message)"
        self.title = title
        self.message = message
    }
}

public enum GoatBotAttachmentLimits {
    /// RN PROVIDER_SEND_TURN_MAX_ATTACHMENTS (contracts/chatAttachment.ts:14).
    public static let maxCount = 100
    /// RN PROVIDER_SEND_TURN_MAX_IMAGE_BYTES (10 MB).
    public static let maxImageBytes = 10 * 1024 * 1024
}

extension GoatBotFullViewModel {
    // MARK: - Composer

    /// RN canSend: the chat can take messages now (the bot's computer is connected).
    public var chatCanSend: Bool { bot?.isConnected == true && chatID != nil }

    public var hasDraft: Bool {
        !composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !attachments.isEmpty
    }

    /// RN `GoatBotEmptyChat` `onSelectStarter`: populates the composer only when empty and ready.
    @discardableResult
    public func applyStarterDraft(_ draft: String) -> Bool {
        guard chatCanSend, composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return false
        }
        composerText = draft
        return true
    }

    /// RN canSubmit: the chat can send and there is a draft (text or attachments).
    public var canSubmit: Bool { chatCanSend && hasDraft }

    /// RN showStopAction: no draft and a turn is running (GoatBotComposer.tsx:114).
    public var showsStop: Bool { !hasDraft && turnRunning }

    /// RN GoatBotComposerMenu items for the current chat.
    public var composerMenuItems: [GoatBotComposerMenuItem] {
        guard let bot else { return [] }
        var items: [GoatBotComposerMenuItem] = []
        if bot.acceptsAttachments {
            items += [.photoLibrary, .takePhoto]
            if bot.maxUploadBytes != nil { items.append(.chooseFiles) }
        }
        if chatCanSend { items += [.newRoutine, .resetSession, .resetBotMemory] }
        return items
    }

    /// A chat that cannot send keeps a dimmed "+" where the server takes attachments (GoatBotComposerMenu.tsx:80-81).
    public var showsComposerMenuButton: Bool {
        chatCanSend ? !composerMenuItems.isEmpty : bot?.acceptsAttachments == true
    }

    public func send() {
        let text = composerText.trimmingCharacters(in: .whitespacesAndNewlines)
        if interceptsClear(text) {
            composerText = ""
            Task { await resetSession() }
            return
        }
        guard canSubmit else { return }
        enqueueMessage(text, attachments: attachments)
        composerText = ""
        attachments = []
    }

    /// Card replies use the same delivery and retry path without consuming the composer's draft.
    func enqueueMessage(_ text: String, attachments sent: [ComposerAttachmentItem]) {
        guard chatCanSend, let bot, let chatID else { return }
        nextClientKey += 1
        let key = "local-\(nextClientKey)"
        let row = GoatBotChatRow(id: key, kind: .user, text: text, createdAt: now(), delivery: .sending)
        var next = rows
        next.append(row)
        replaceRows(next)
        dispatch(text: text, attachments: sent, key: key, botID: bot.id, chatID: chatID)
    }

    func dispatch(text: String, attachments: [ComposerAttachmentItem], key: String, botID: String, chatID: String) {
        let captured = generation
        sentAttachmentsByKey[key] = attachments
        Task { [weak self] in
            guard let self else { return }
            do {
                try await self.service.send(botID: botID, chatID: chatID, text: text, attachments: attachments, clientKey: key)
            } catch {
                guard captured == self.generation, let index = self.rowIndexByID[key] else { return }
                self.rows[index].delivery = .failed(rejection: nil, reason: nil)
                self.refreshFeedRow(at: index)
            }
        }
    }

    /// RN Retry: the same message again under its key.
    public func retry(rowID: String) {
        guard let index = rowIndexByID[rowID], chatCanSend, let bot, let chatID else { return }
        switch rows[index].delivery {
        case .failed(rejection: nil, _), .waitingForConnection: break
        default: return
        }
        rows[index].delivery = .sending
        refreshFeedRow(at: index)
        dispatch(text: rows[index].text, attachments: sentAttachmentsByKey[rowID] ?? [], key: rowID, botID: bot.id, chatID: chatID)
    }

    /// RN Edit (offered with text and no attachments): the words go back to the box and the failed copy leaves the chat.
    public func edit(rowID: String) {
        guard let row = rows.first(where: { $0.id == rowID }), !row.text.isEmpty,
              (sentAttachmentsByKey[rowID] ?? []).isEmpty else { return }
        composerText = row.text
        sentAttachmentsByKey[rowID] = nil
        replaceRows(rows.filter { $0.id != rowID })
    }

    public func canEdit(rowID: String) -> Bool {
        guard let row = rows.first(where: { $0.id == rowID }) else { return false }
        return !row.text.isEmpty && (sentAttachmentsByKey[rowID] ?? []).isEmpty
    }

    public func discard(rowID: String) {
        guard rowIndexByID[rowID] != nil else { return }
        sentAttachmentsByKey[rowID] = nil
        replaceRows(rows.filter { $0.id != rowID })
    }

    /// RN turn stop; the pending state holds until the host reports the turn ended.
    public func stop() async {
        guard showsStop, !stopPending, let bot, let chatID else { return }
        stopPending = true
        let captured = generation
        do {
            try await service.stopTurn(botID: bot.id, chatID: chatID)
        } catch {
            guard captured == generation else { return }
            stopPending = false
            if !(error is CancellationError) { banner = Self.message(for: error) }
        }
    }

    // MARK: - Attachments

    /// Copies picked files into the chat's staging folder (RN pickComposerFiles), under the RN count and image limits.
    public func stageFiles(_ urls: [URL]) {
        for url in urls {
            let accessing = url.startAccessingSecurityScopedResource()
            defer { if accessing { url.stopAccessingSecurityScopedResource() } }
            do {
                let data = try Data(contentsOf: url)
                stageData(data, fileName: url.lastPathComponent, mimeType: Self.mimeType(for: url), failureTitle: GoatBotChatCopy.attachFailed)
            } catch {
                attachmentAlert = GoatBotAlertMessage(title: GoatBotChatCopy.attachFailed, message: "Failed to read '\(url.lastPathComponent)'.")
            }
        }
    }

    /// Stages one photo or file the pickers handed over as data. A pick that started before a chat switch
    /// (expectedGeneration no longer current) is dropped.
    public func stageData(
        _ data: Data,
        fileName: String,
        mimeType: String,
        failureTitle: String,
        expectedGeneration: Int? = nil
    ) {
        if let expectedGeneration, expectedGeneration != generation { return }
        guard attachments.count < GoatBotAttachmentLimits.maxCount else {
            attachmentAlert = GoatBotAlertMessage(
                title: failureTitle,
                message: "You can attach up to \(GoatBotAttachmentLimits.maxCount) files per message."
            )
            return
        }
        let name = fileName.trimmingCharacters(in: .whitespaces).isEmpty ? "file" : fileName
        if mimeType.hasPrefix("image/") && data.count > GoatBotAttachmentLimits.maxImageBytes {
            attachmentAlert = GoatBotAlertMessage(title: failureTitle, message: "'\(name)' exceeds the 10 MB attachment limit.")
            return
        }
        do {
            let folder = attachmentStagingDirectory
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            nextClientKey += 1
            let safeName = name.replacingOccurrences(of: "/", with: "_")
            let staged = folder.appendingPathComponent("\(nextClientKey)-\(safeName)")
            try data.write(to: staged, options: .atomic)
            attachments.append(
                ComposerAttachmentItem(
                    id: "att-\(nextClientKey)",
                    fileName: safeName,
                    mimeType: mimeType,
                    sizeLabel: ByteCountFormatter.string(fromByteCount: Int64(data.count), countStyle: .file),
                    localURI: staged.absoluteString
                )
            )
        } catch {
            attachmentAlert = GoatBotAlertMessage(title: failureTitle, message: error.localizedDescription)
        }
    }

    /// RN Remove {name}: the local copy is deleted with the tile.
    public func removeAttachment(id: String) {
        guard let item = attachments.first(where: { $0.id == id }) else { return }
        attachments.removeAll { $0.id == id }
        if let url = URL(string: item.localURI) { try? FileManager.default.removeItem(at: url) }
    }

    func discardStagedAttachments() {
        for item in attachments {
            if let url = URL(string: item.localURI) { try? FileManager.default.removeItem(at: url) }
        }
        attachments = []
    }

    public func dismissAttachmentAlert() { attachmentAlert = nil }

    /// A pick that failed before staging (camera unavailable, unreadable photo).
    public func reportAttachmentFailure(title: String, message: String, expectedGeneration: Int? = nil) {
        if let expectedGeneration, expectedGeneration != generation { return }
        attachmentAlert = GoatBotAlertMessage(title: title, message: message)
    }

    static func mimeType(for url: URL) -> String {
        #if canImport(UniformTypeIdentifiers)
        if let type = UTType(filenameExtension: url.pathExtension), let mime = type.preferredMIMEType { return mime }
        #endif
        return "application/octet-stream"
    }

    // MARK: - Reset session and bot memory

    /// RN onClearSession (GoatBotScreen.tsx:1330-1346): no confirmation; a failure says so.
    public func resetSession() async {
        guard chatCanSend, let bot, let chatID, !resetBusy else { return }
        resetBusy = true
        defer { resetBusy = false }
        let captured = generation
        do {
            try await service.resetSession(botID: bot.id, chatID: chatID)
        } catch {
            guard captured == generation, !(error is CancellationError) else { return }
            alert = GoatBotAlertMessage(title: GoatBotChatCopy.resetSessionFailed, message: Self.message(for: error))
        }
    }

    /// RN confirmResetMobileBotMemory: asks first.
    public func requestResetBotMemory() {
        guard chatCanSend else { return }
        pendingMemoryReset = true
    }

    public func cancelResetBotMemory() { pendingMemoryReset = false }

    public func confirmResetBotMemory() async {
        guard pendingMemoryReset, let bot, !resetBusy else { return }
        pendingMemoryReset = false
        resetBusy = true
        defer { resetBusy = false }
        let captured = generation
        do {
            try await service.resetBotMemory(botID: bot.id)
            guard captured == generation else { return }
            alert = GoatBotAlertMessage(title: GoatBotChatCopy.resetBotMemory, message: GoatBotChatCopy.resetMemoryDone)
        } catch {
            guard captured == generation, !(error is CancellationError) else { return }
            alert = GoatBotAlertMessage(title: GoatBotChatCopy.resetBotMemory, message: Self.message(for: error))
        }
    }

    public func dismissAlert() { alert = nil }
}

