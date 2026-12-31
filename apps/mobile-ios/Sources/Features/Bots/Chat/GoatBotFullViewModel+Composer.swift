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

    /// What the button of the model picker stands for: the account for its mark, and all of it for VoiceOver.
    var activeModelPhrase: ComposerRailPhrase? {
        guard let state = activeModelState ?? bot?.modelState else { return nil }
        let config = state.configuration
        let model = ComposerModelOption.resolve(
            in: state.availableModels, modelID: config.modelID, providerInstanceID: config.providerInstanceID, fallbackProviderID: state.providerID
        )
        return ComposerRailPhrase(
            config: config, descriptors: model?.optionDescriptors ?? [], supportsEffort: model?.supportsReasoningEffort ?? true,
            providerLabel: model?.providerLabel ?? config.providerInstanceID ?? state.providerID, model: model, models: state.availableModels
        )
    }

    public var canOpenModelPicker: Bool {
        guard chatCanSend, !isDemo else { return false }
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
        !composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || attachmentSlotsInUse > 0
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

    /// RN canSubmit: the chat can send and there is a draft (text or attachments). A photo that is still being copied or made
    /// smaller belongs to it. A queued message that is being changed keeps its own files, so it needs words and waits for nothing.
    public var canSubmit: Bool {
        guard queuedEdit == nil else {
            return chatCanCompose && !composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }
        return chatCanCompose && hasDraft && attachmentsBeingPrepared == 0 &&
            (attachments.isEmpty || !parity.live.attachmentRelayUnavailable)
    }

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
        if chatCanSend { items.append(.newRoutine) }
        // The demo has no session and no memory to reset.
        if chatCanSend, !isDemo { items += [.resetSession, .resetBotMemory] }
        return items
    }

    /// A chat that cannot send keeps a dimmed "+" where the server takes attachments (GoatBotComposerMenu.tsx:80-81).
    public var showsComposerMenuButton: Bool {
        chatCanSend ? !composerMenuItems.isEmpty : bot?.acceptsAttachments == true
    }

    var secretScope: String { "bot-chat:\(chatID ?? "")" }

    public func send() { send(followUp: nil) }

    func send(followUp: ComposerFollowUpBehavior?) {
        let text = composerText.trimmingCharacters(in: .whitespacesAndNewlines)
        if interceptsClear(text) {
            composerText = ""
            Task { await resetSession() }
            return
        }
        guard canSubmit, ComposerSecretState.shared.allowsText(text, in: secretScope),
              allowsAIData(resume: { $0.send(followUp: followUp) }) else { return }
        guard enqueueMessage(text, attachments: attachments, quote: composerQuote, followUp: followUp) else { return }
        composerText = ""
        composerQuote = nil
        attachments = []
        draftStore?.flush()
        face.cues.messageSent()
    }

    static func classifySendFailure(_ error: any Error) -> (GoatBotRejection?, GoatBotFailureReason?) {
        switch error {
        // The busy connection says so in the app's language.
        case GoatCoreError.environmentOffline, GoatCoreError.transportBackpressure: return (nil, .connection)
        default: break
        }
        // The error's own words, before any translation.
        let lowered = ((error as? GoatBotServiceError)?.message ?? error.englishDescription).lowercased()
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
        // The host stores a picked capability in another form than the composer sends it.
        guard !row.showsText else { return row.plainText.trimmingCharacters(in: .whitespacesAndNewlines) }
        return "files:" + row.attachments.map { ($0.name as NSString).deletingPathExtension }.joined(separator: "/")
    }

    /// Preserves local optimistic `local-*` user rows that are still in-flight or failed (so Retry/Edit/Discard
    /// stays available) while dropping any optimistic row only once the server snapshot echoes a NEW matching user
    /// message beyond the baseline count present when the message was enqueued.
    /// `keepsSent` also holds on to a message the computer has taken, for a page that was put together before that.
    static func reconcileOptimisticRows(
        existing: [GoatBotChatRow],
        incoming: [GoatBotChatRow],
        baselineCounts: [String: Int] = [:],
        sentAfter: [String: UInt64] = [:],
        keepsSent: Bool = false
    ) -> [GoatBotChatRow] {
        let localOptimistic = existing.filter { row in
            guard row.kind == .user, row.id.hasPrefix("local-") else { return false }
            switch row.delivery {
            case .sending, .queued, .waitingForConnection, .failed:
                return true
            case .sent, .delivered, .read:
                return keepsSent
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
            // An older page can have the same words. Only a line written after the send can be this message.
            let incomingTotal = sentAfter[row.id].map { sent in
                incoming.count { $0.kind == .user && ($0.origin.seq ?? .max) > sent && matchKey($0) == trimmed }
            } ?? incomingCountByText[trimmed, default: 0]
            let alreadyConsumed = consumedNewByText[trimmed, default: 0]
            if !trimmed.isEmpty, incomingTotal > baseline + alreadyConsumed {
                consumedNewByText[trimmed, default: 0] = alreadyConsumed + 1
                continue
            }
            preserved.append(row)
        }
        return preserved.isEmpty ? incoming : incoming + preserved
    }

    // MARK: - Attachments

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
        guard let home = attachmentHome(of: expectedGeneration) else { return }
        unsentFiles[home.chat].alert = GoatBotAlertMessage(title: title, message: message)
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
        // The link's own way finds the computer by the id this phone paired it under.
        if let host = artifact.host {
            let query = (artifact.version.map { "version=\($0)&" } ?? "") + "host=" + host
            if let url = URL(string: "\(GoatArtifactLink.scheme)://v1/\(artifact.artifactID)?\(query)") { openChatLink(url) }
            return
        }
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

    public var showsChatSwitcher: Bool {
        guard let bot, bot.chatTabsSupported, let first = chats.first else { return false }
        return chats.count > 1 || first.title != bot.name
    }

    public var canOpenNewChat: Bool { bot?.chatTabsSupported == true && bot?.isConnected == true }

    public func newChat() async {
        guard canOpenNewChat, let bot, openingChats.insert([bot.machineID, bot.id]).inserted else { return }
        defer { openingChats.remove([bot.machineID, bot.id]) }
        let captured = generation
        do {
            let chat = try await service.openChat(botID: bot.id)
            guard captured == generation else { return }
            chats.append(chat)
            pickChat(chat.id)
        } catch {
            guard captured == generation, !(error is CancellationError) else { return }
            banner = Self.message(for: error)
        }
    }

    /// Renames the selected chat tab through the host's `rename_thread` operation. The old title remains in the tab list
    /// until the host accepts the write.
    @discardableResult
    public func renameChatTab(_ chatID: String, title: String) async -> Bool {
        let cleanTitle = GoatBotChatTabRename.normalizedTitle(title)
        switch GoatBotChatTabRename.validation(for: cleanTitle) {
        case .empty:
            banner = GoatBotHomeL10n.chatTabNameEmpty(GoatL10n.activeLocale)
            return false
        case .tooLong:
            banner = GoatBotHomeL10n.chatTabNameTooLong(GoatL10n.activeLocale)
            return false
        case .valid:
            break
        }
        guard let bot, let renamer = service as? any GoatBotChatTabRenaming else {
            banner = GoatBotHomeL10n.chatTabRenameFailed(GoatL10n.sourceText("This computer cannot rename chat tabs."), GoatL10n.activeLocale)
            return false
        }
        let captured = generation
        let baseline = chatCardTitles[chatID]?.sequence ?? 0
        do {
            try await renamer.renameChatTab(botID: bot.id, chatID: chatID, title: cleanTitle)
            guard captured == generation else { return false }
            guard let index = chats.firstIndex(where: { $0.id == chatID }) else { return true }
            // The card stream can pass both this rename and a later one before the RPC returns.
            if let latest = chatCardTitles[chatID], latest.sequence > baseline, latest.origin == .person { return true }
            let sequence = chatCardTitles[chatID]?.sequence ?? baseline
            chatCardTitles[chatID] = ChatTitle(text: cleanTitle, sequence: sequence, origin: .pendingRename)
            chats[index] = GoatBotChat(id: chatID, title: cleanTitle)
            return true
        } catch {
            guard captured == generation, !(error is CancellationError) else { return false }
            banner = GoatBotHomeL10n.chatTabRenameFailed(Self.message(for: error), GoatL10n.activeLocale)
            return false
        }
    }

    /// The chats a person can bring back, the most recently closed first.
    public var closedChats: [GoatBotChat] {
        var seen = Set(chats.map(\.id))
        return (recentlyClosedChats + (bot?.closedChats ?? [])).filter { seen.insert($0.id).inserted }.map { withCardTitle($0) }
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
                chats.append(withCardTitle(chat.title == chat.id ? GoatBotChat(id: chat.id, title: closed.title) : chat))
            }
            pickChat(chat.id)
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
            if chatID == id, let first = chats.first {
                releaseRequestedChat()
                switchChat(to: first.id, clearRows: true)
            }
        } catch {
            guard captured == generation, !(error is CancellationError) else { return }
            banner = Self.message(for: error)
        }
    }
}

