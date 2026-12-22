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

    /// Active provider ID for the composer model pill glyph (e.g. `"codex"`, `"claude"`, `"gemini"`).
    public var activeProviderID: String? {
        activeModelState?.providerID ?? bot?.modelState?.providerID
    }

    public var activeModelLabel: String? {
        let label = (activeModelState ?? bot?.modelState)?.configuration.modelLabel
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return label?.isEmpty == false ? label : nil
    }

    public var canOpenModelPicker: Bool {
        guard chatCanSend else { return false }
        if let state = activeModelState ?? bot?.modelState {
            return state.canChange
        }
        return true
    }

    public func presentModelPicker() {
        guard canOpenModelPicker else { return }
        isModelPickerPresented = true
    }

    public func dismissModelPicker() {
        isModelPickerPresented = false
    }

    public func updateModel(_ configuration: ComposerConfiguration) {
        guard let bot, let chatID else { return }
        let switchState = modelSwitchState
        let currentState = activeModelState ?? bot.modelState
        if switchState.inFlightCount == 0 {
            switchState.baselineBeforeChain = currentState
            switchState.lastCommittedModelState = nil
        }
        if turnRunning, switchState.runningProviderInstanceID == nil {
            syncRunningProviderState(turnRunning: true, snapshotProviderInstanceID: nil)
        }
        let models = currentState?.availableModels ?? []
        let matched = ComposerModelOption.resolve(
            in: models,
            modelID: configuration.modelID,
            providerInstanceID: configuration.providerInstanceID
        )
        var nextConfig = configuration
        if nextConfig.providerInstanceID == nil {
            nextConfig.providerInstanceID = matched?.providerInstanceID
        }
        let nextProviderID = matched?.providerLabel
            ?? nextConfig.providerInstanceID
            ?? currentState?.providerID
        activeModelState = GoatBotModelState(
            providerID: nextProviderID,
            configuration: nextConfig,
            availableModels: models,
            canChange: currentState?.canChange ?? true,
            canUpdateRuntime: currentState?.canUpdateRuntime ?? true
        )
        switchState.requestSeq &+= 1
        let seq = switchState.requestSeq
        switchState.inFlightCount += 1
        let captured = generation
        let previousTask = switchState.chainTask
        let serviceBotID = canonicalServiceBotID(for: bot)
        let nextTask = Task { [weak self] in
            _ = await previousTask?.value
            guard let self else { return }
            guard captured == self.generation else { return }
            let state = self.modelSwitchState
            // Coalesce intermediate queued requests if a newer switch was enqueued while waiting.
            guard seq == state.requestSeq else {
                state.inFlightCount = max(0, state.inFlightCount - 1)
                return
            }
            do {
                let updated = try await self.service.updateModel(
                    botID: serviceBotID,
                    chatID: chatID,
                    configuration: nextConfig
                )
                guard captured == self.generation else { return }
                state.inFlightCount = max(0, state.inFlightCount - 1)
                state.lastCommittedModelState = updated
                state.lastCommittedAt = self.now()
                if seq == state.requestSeq {
                    self.activeModelState = updated
                }
            } catch {
                guard captured == self.generation else { return }
                state.inFlightCount = max(0, state.inFlightCount - 1)
                if seq == state.requestSeq {
                    self.activeModelState = state.lastCommittedModelState ?? state.baselineBeforeChain
                    if !(error is CancellationError) {
                        self.banner = Self.message(for: error)
                    }
                }
            }
        }
        switchState.chainTask = nextTask
    }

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
        let key = "local-\(UUID().uuidString)"
        let row = GoatBotChatRow(
            id: key, kind: .user, text: text, createdAt: now(), delivery: .sending,
            attachments: sent.map(ThreadMessageAttachment.init(onPhone:))
        )
        let match = Self.matchKey(row)
        optimisticBaselineUserCountByKey[key] = rows.filter {
            $0.kind == .user && !$0.id.hasPrefix("local-") && Self.matchKey($0) == match
        }.count
        var next = rows
        next.append(row)
        replaceRows(next)
        clearUnreadOnUserSend()
        dispatch(text: text, attachments: sent, key: key, botID: bot.id, chatID: chatID)
    }

    func dispatch(text: String, attachments: [ComposerAttachmentItem], key: String, botID: String, chatID: String) {
        let captured = generation
        sentAttachmentsByKey[key] = attachments
        Task { [weak self] in
            guard let self else { return }
            do {
                try await self.service.send(botID: botID, chatID: chatID, text: text, attachments: attachments, clientKey: key)
                guard captured == self.generation else { return }
                if let index = self.rowIndexByID[key], self.rows[index].delivery == .sending {
                    self.rows[index].delivery = .sent
                    self.refreshFeedRow(at: index)
                }
            } catch {
                guard captured == self.generation, let index = self.rowIndexByID[key] else { return }
                let (rejection, reason) = Self.classifySendFailure(error)
                self.rows[index].delivery = .failed(rejection: rejection, reason: reason)
                self.refreshFeedRow(at: index)
            }
        }
    }

    static func classifySendFailure(_ error: any Error) -> (GoatBotRejection?, GoatBotFailureReason?) {
        if case GoatCoreError.environmentOffline = error {
            return (nil, .connection)
        }
        let lowered = Self.message(for: error).lowercased()
        if lowered.contains("larger than 64 kb") || lowered.contains("payload_too_large") {
            return (.tooLarge, nil)
        }
        if lowered.contains("attachment expired") {
            return (.attachmentExpired, nil)
        }
        if lowered.contains("offline") || lowered.contains("not connected") || lowered.contains("connection") || lowered.contains("socket") || lowered.contains("timed out") {
            return (nil, .connection)
        }
        if lowered.contains("hub") || lowered.contains("pool") || lowered.contains("roster") || lowered.contains("getting ready") || lowered.contains("reopen") || lowered.contains("no longer available") {
            return (nil, .preparing)
        }
        if lowered.contains("provider") {
            return (nil, .provider)
        }
        return (nil, .rejected)
    }

    /// What tells a message's own row and the host's copy of it apart from other messages: its words, or its file names
    /// when it has none. Extensions are left out because the upload turns a HEIC photo into a JPEG.
    static func matchKey(_ row: GoatBotChatRow) -> String {
        guard !row.showsText else { return row.text.trimmingCharacters(in: .whitespacesAndNewlines) }
        return "files:" + row.attachments.map { ($0.name as NSString).deletingPathExtension }.joined(separator: "/")
    }

    /// Preserves local optimistic `local-*` user rows that are still in-flight or failed (so Retry/Edit/Discard
    /// stays available) while dropping any optimistic row only once the server snapshot echoes a NEW matching user
    /// message beyond the baseline count present when the message was enqueued.
    static func reconcileOptimisticRows(
        existing: [GoatBotChatRow],
        incoming: [GoatBotChatRow],
        baselineCounts: [String: Int] = [:]
    ) -> [GoatBotChatRow] {
        let localOptimistic = existing.filter { row in
            guard row.kind == .user, row.id.hasPrefix("local-") else { return false }
            switch row.delivery {
            case .sending, .queued, .waitingForConnection, .failed:
                return true
            case .sent, .delivered, .read:
                return false
            }
        }
        guard !localOptimistic.isEmpty else { return incoming }

        let incomingIDs = Set(incoming.map(\.id))
        var incomingCountByText: [String: Int] = [:]
        for row in incoming where row.kind == .user {
            let trimmed = matchKey(row)
            if !trimmed.isEmpty {
                incomingCountByText[trimmed, default: 0] += 1
            }
        }
        var consumedNewByText: [String: Int] = [:]
        var preserved: [GoatBotChatRow] = []
        for row in localOptimistic {
            if case .failed = row.delivery {
                preserved.append(row)
                continue
            }
            // Addressed to another bot: the host writes it to that bot's chat, and its own send removes this row.
            if row.id.hasPrefix("local-bot-") {
                preserved.append(row)
                continue
            }
            if incomingIDs.contains(row.id) {
                continue
            }
            let trimmed = matchKey(row)
            let baseline = baselineCounts[row.id] ?? 0
            let incomingTotal = incomingCountByText[trimmed, default: 0]
            let alreadyConsumed = consumedNewByText[trimmed, default: 0]
            if !trimmed.isEmpty, incomingTotal > baseline + alreadyConsumed {
                consumedNewByText[trimmed, default: 0] = alreadyConsumed + 1
                continue
            }
            preserved.append(row)
        }
        return preserved.isEmpty ? incoming : incoming + preserved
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
        optimisticBaselineUserCountByKey[rowID] = nil
        replaceRows(rows.filter { $0.id != rowID })
    }

    public func canEdit(rowID: String) -> Bool {
        guard let row = rows.first(where: { $0.id == rowID }) else { return false }
        return !row.text.isEmpty && (sentAttachmentsByKey[rowID] ?? []).isEmpty
    }

    public func discard(rowID: String) {
        guard rowIndexByID[rowID] != nil else { return }
        sentAttachmentsByKey[rowID] = nil
        optimisticBaselineUserCountByKey[rowID] = nil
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
            if captured == generation {
                hasLoadedOlderPages = false
            }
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

    // MARK: - Artifacts and chats

    public func openArtifact(_ artifact: GoatBotArtifactRef) {
        // An artifact without its own machine is the open chat's (RN passes the chat's environmentId,
        // GoatBotNativeFeed.tsx:690-697).
        let owned = artifact.machineID != nil ? artifact : GoatBotArtifactRef(
            artifactID: artifact.artifactID, title: artifact.title, version: artifact.version,
            machineLabel: artifact.machineLabel, machineID: bot?.machineID
        )
        presentedArtifact = owned
        navigation.openArtifact(owned)
    }

    public func dismissArtifact() { presentedArtifact = nil }

    /// RN shows the tab strip only with two or more open chats on a supporting host.
    public var showsChatSwitcher: Bool { bot?.chatTabsSupported == true && chats.count > 1 }

    public var canOpenNewChat: Bool { bot?.chatTabsSupported == true && bot?.isConnected == true }

    public func newChat() async {
        guard canOpenNewChat, let bot else { return }
        let captured = generation
        do {
            let chat = try await service.openChat(botID: bot.id)
            guard captured == generation else { return }
            chats.append(chat)
            selectChat(chat.id)
        } catch {
            guard captured == generation, !(error is CancellationError) else { return }
            banner = Self.message(for: error)
        }
    }

    /// The chats a person can bring back, the most recently closed first.
    public var closedChats: [GoatBotChat] {
        var seen = Set(chats.map(\.id))
        return (recentlyClosedChats + (bot?.closedChats ?? [])).filter { seen.insert($0.id).inserted }
    }

    /// Brings a closed chat back as the open one (Web BotChatTabBar onReopen).
    public func reopenChat(_ id: String) async {
        guard canOpenNewChat, !isReopeningChat, let bot, let closed = closedChats.first(where: { $0.id == id }) else { return }
        let captured = generation
        isReopeningChat = true
        defer { isReopeningChat = false }
        do {
            let chat = try await service.reopenChat(botID: bot.id, chatID: id)
            guard captured == generation else { return }
            recentlyClosedChats.removeAll { $0.id == chat.id }
            if !chats.contains(where: { $0.id == chat.id }) {
                chats.append(chat.title == chat.id ? GoatBotChat(id: chat.id, title: closed.title) : chat)
            }
            selectChat(chat.id)
        } catch {
            guard captured == generation, !(error is CancellationError) else { return }
            banner = Self.message(for: error)
        }
    }

    /// Long press on any tab but the first asks first (MobileBotChatSwitcher.tsx:176-181).
    public func requestCloseChat(_ id: String) {
        guard let first = chats.first, first.id != id, chats.contains(where: { $0.id == id }) else { return }
        pendingCloseChatID = id
    }

    public func cancelCloseChat() { pendingCloseChatID = nil }

    public func confirmCloseChat() async {
        guard let id = pendingCloseChatID, let bot else { return }
        pendingCloseChatID = nil
        let captured = generation
        do {
            try await service.closeChat(botID: bot.id, chatID: id)
            guard captured == generation else { return }
            if let closed = chats.first(where: { $0.id == id }) {
                recentlyClosedChats.removeAll { $0.id == id }
                recentlyClosedChats.insert(closed, at: 0)
            }
            chats.removeAll { $0.id == id }
            if chatID == id, let first = chats.first { switchChat(to: first.id, clearRows: true) }
        } catch {
            guard captured == generation, !(error is CancellationError) else { return }
            banner = Self.message(for: error)
        }
    }
}

