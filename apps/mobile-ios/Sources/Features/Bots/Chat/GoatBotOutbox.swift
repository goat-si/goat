import Foundation

/// Sends the messages people wrote to their bots, one at a time per chat, and keeps the ones that have not gone out: over
/// an app restart, while the computer is offline, and while another chat is open.
@MainActor
final class GoatBotOutbox {
    static let shared = GoatBotOutbox(
        folder: URL.applicationSupportDirectory.appendingPathComponent("goat-bot-outbox", isDirectory: true), defaults: .standard
    )

    enum Outcome: Equatable {
        case sending
        case sent
        case waiting
        case failed(GoatBotRejection?, GoatBotFailureReason?)
    }

    private let folder: URL?
    private let files: GoatBotOutboxFileBackend
    private var backend: any GoatBotOutboxBackend
    private var hasCore = false
    private var lanes: Set<String> = []
    private var observers: [UUID: (String, Outcome) -> Void] = [:]
    /// The picked files of this session's messages. After a restart the copies in the folder take their place.
    private var picked: [String: [ComposerAttachmentItem]] = [:]
    /// The computers this phone was paired with when the outbox last looked, kept over a restart.
    private let defaults: UserDefaults?
    private var pairedSeen: Set<String> = []
    private static let pairedKey = "goat.botOutbox.pairedComputers"

    /// Without a folder the messages live as long as this object.
    init(folder: URL? = nil, defaults: UserDefaults? = nil) {
        self.folder = folder
        self.defaults = defaults
        files = GoatBotOutboxFileBackend(folder: folder)
        backend = files
    }

    /// Moves to the Rust core's store as soon as the app's client has one, and drops what a removed computer left behind.
    func attach(_ client: any GoatCoreClientProtocol) {
        guard folder != nil, let live = unwrapReadySyncLiveBotClient(client) else { return }
        #if canImport(GoatClientCore)
        if !hasCore, let core = live.goatBotOutboxBackend(files: files) {
            backend = core
            hasCore = true
        }
        #endif
        // The saved computers may still be unread, and then a missing one was not removed. Asked first: once they are read
        // they stay read, and they join the list in the same step.
        guard !live.hasPendingHydrationRetry else { return }
        keepOnly(paired: Set(live.lock.withLock { live.pairedMachines.keys }))
    }

    /// Deletes the unsent messages of computers that are no longer paired. A computer that is only offline stays paired.
    func keepOnly(paired: Set<String>) {
        // Nothing paired and nothing seen in this run can also be a list that has not loaded.
        if paired.isEmpty, pairedSeen.isEmpty { return }
        let before = pairedSeen.union(defaults?.stringArray(forKey: Self.pairedKey) ?? [])
        for environmentID in before.subtracting(paired) {
            guard let view = try? backend.view(environmentID: environmentID) else { continue }
            acknowledge(view.entries.map(\.record.clientKey), environmentID: environmentID)
        }
        pairedSeen = paired
        if before != paired { defaults?.set(paired.sorted(), forKey: Self.pairedKey) }
    }

    /// Tells `report` what became of each message until the returned token goes away.
    func observe(_ report: @escaping (_ clientKey: String, _ outcome: Outcome) -> Void) -> GoatBotOutboxObservation {
        let id = UUID()
        observers[id] = report
        return GoatBotOutboxObservation { [weak self] in Task { @MainActor in self?.observers[id] = nil } }
    }

    func entries(environmentID: String, chatID: String) -> [GoatBotOutboxEntry] {
        do {
            return try backend.view(environmentID: environmentID).entries.filter { $0.record.bot.threadId == chatID && $0.state != .accepted }
        } catch {
            GoatCoreLog.error("Bot outbox could not be read: \(error)")
            return []
        }
    }

    /// Keeps the message. After this returns it is on disk and `pump` may send it.
    func submit(_ record: GoatBotOutboxRecord, attachments: [ComposerAttachmentItem]) throws {
        var record = record
        // A message tried again already has its copies, and they can be the only ones. Only new ones go when it is not saved.
        let hadCopies = folder.map { FileManager.default.fileExists(atPath: $0.appendingPathComponent("files/\(record.clientKey)").path) } ?? false
        do {
            record.attachments = try attachments.map { try keep($0, for: record.clientKey) }
            _ = try backend.apply(.submit(record), environmentID: record.bot.environmentId)
        } catch {
            if !hadCopies { forget(record.clientKey) }
            throw error
        }
        picked[record.clientKey] = attachments
    }

    /// False when the outbox does not hold this message. Throws when it does and the new state could not be saved.
    func retry(clientKey: String, environmentID: String) throws -> Bool {
        try backend.apply(.retry(clientKey: clientKey), environmentID: environmentID).entries.contains { $0.record.clientKey == clientKey && $0.state == .waiting }
    }

    func discard(clientKey: String, environmentID: String) {
        guard let view = try? backend.apply(.discard(clientKey: clientKey), environmentID: environmentID),
              !view.entries.contains(where: { $0.record.clientKey == clientKey }) else { return }
        forget(clientKey)
    }

    /// The host shows these messages itself, so nothing is left to send.
    func acknowledge(_ keys: [String], environmentID: String) {
        guard !keys.isEmpty else { return }
        _ = try? backend.apply(.acknowledge(keys: keys), environmentID: environmentID)
        keys.forEach(forget)
    }

    /// Sends what waits for this chat, oldest first. A failed message does not hold the ones after it, but a lost
    /// connection stops the queue until the next call.
    func pump(environmentID: String, chatID: String, service: any GoatBotFullServicing) {
        let lane = environmentID + "\n" + chatID
        guard lanes.insert(lane).inserted else { return }
        Task {
            defer { lanes.remove(lane) }
            while let record = next(environmentID, chatID) {
                report(record.clientKey, .sending)
                guard await deliver(record, service) else {
                    for entry in entries(environmentID: environmentID, chatID: chatID) where entry.state == .waiting { report(entry.record.clientKey, .waiting) }
                    return
                }
            }
        }
    }

    /// Sends what waits on every computer that is online, for chats that are not open.
    func pumpAll(environmentIDs: [String], service: any GoatBotFullServicing) {
        for environmentID in environmentIDs {
            let waiting = (try? backend.view(environmentID: environmentID).entries.filter { $0.state == .waiting }) ?? []
            for (chatID, records) in Dictionary(grouping: waiting.map(\.record), by: \.bot.threadId) {
                Task {
                    // Right after a reconnect the bot is not known yet. Its messages keep waiting for the next call.
                    guard let first = records.first, await service.canReach(botID: first.serviceBotID, chatID: chatID) else { return }
                    pump(environmentID: environmentID, chatID: chatID, service: service)
                }
            }
        }
    }

    /// Attaches a live workspace client and pumps waiting bot messages across all currently online machines.
    func pumpOnline(workspace: WorkspaceViewModel) {
        guard workspace.client is any GoatBotClientCalls, !(workspace.client is PreviewGoatCoreClient) else { return }
        attach(workspace.client)
        let online = (workspace.snapshot?.machines ?? []).filter { $0.status == .online }.map(\.id).sorted()
        guard !online.isEmpty else { return }
        pumpAll(environmentIDs: online, service: ClientGoatBotFullService(client: workspace.client))
    }

    func attachments(of record: GoatBotOutboxRecord) -> [ComposerAttachmentItem] {
        picked[record.clientKey] ?? keptAttachments(of: record)
    }

    /// The copies this outbox made. The picked files may be gone or changed by the time the message goes out.
    private func keptAttachments(of record: GoatBotOutboxRecord) -> [ComposerAttachmentItem] {
        record.attachments.map { file in
            let kept = file.path.hasPrefix("files/") ? folder?.appendingPathComponent(file.path).absoluteString : nil
            return ComposerAttachmentItem(
                id: file.id, fileName: file.name, mimeType: file.mimeType, sizeLabel: file.sizeLabel, localURI: kept ?? file.path
            )
        }
    }

    // MARK: - Sending

    private func next(_ environmentID: String, _ chatID: String) -> GoatBotOutboxRecord? {
        do {
            return try backend.apply(.beginNext(threadID: chatID), environmentID: environmentID).send
        } catch {
            GoatCoreLog.error("Bot outbox could not start a message: \(error)")
            return nil
        }
    }

    private enum FailureDisposition {
        case transientDrop
        case ambiguousTimeout
        case permanentEntryFailure
    }

    /// Distinguishes pre-send / transient transport drops (keep waiting, preserve FIFO, stop pump)
    /// from ambiguous timeouts (mark failed to prevent duplicate sends, stop pump without burning queue)
    /// and per-message rejections (mark failed/rejected, continue pumping subsequent messages).
    private static func failureDisposition(
        for error: any Error,
        rejection: GoatBotRejection?,
        reason: GoatBotFailureReason?
    ) -> FailureDisposition {
        guard rejection == nil else { return .permanentEntryFailure }
        let lowered = ((error as? GoatBotServiceError)?.message ?? error.englishDescription).lowercased()
        let isTimeout = lowered.contains("timed out") || lowered.contains("timeout")
        if isTimeout || reason == .unknownDelivery {
            return .ambiguousTimeout
        }
        switch error {
        case GoatCoreError.environmentOffline, GoatCoreError.transportBackpressure:
            return .transientDrop
        default:
            break
        }
        if reason == .preparing || reason == .connection {
            return .transientDrop
        }
        return .permanentEntryFailure
    }

    /// Re-queues a transiently dropped head message back to `.waiting` without discarding or risking
    /// data loss on any queued messages behind it. Uses atomic in-place requeue on `GoatBotOutboxFileBackend`
    /// and crash-safe `.failed` + `.retry` on `RustGoatBotOutboxBackend`.
    private func requeueTransientDrop(
        clientKey: String,
        environmentID: String,
        failure: String
    ) {
        if let fileBackend = backend as? GoatBotOutboxFileBackend,
           (try? fileBackend.requeueInPlace(clientKey: clientKey, environmentID: environmentID)) == true {
            return
        }
        _ = try? backend.apply(.failed(clientKey: clientKey, failure: failure), environmentID: environmentID)
        _ = try? backend.apply(.retry(clientKey: clientKey), environmentID: environmentID)
    }

    /// False when the connection is gone or timed out, so queued messages behind this one are not burned.
    private func deliver(_ record: GoatBotOutboxRecord, _ service: any GoatBotFullServicing) async -> Bool {
        let key = record.clientKey, environmentID = record.bot.environmentId
        let attachments = keptAttachments(of: record)
        if let address = record.addressedBot {
            GoatBotPendingSendTargetBridge.shared.register(GoatBotComposerTarget(botID: address.botID, name: address.name), clientKey: key)
        }
        do {
            guard attachments.allSatisfy(Self.isOnPhone) else { throw GoatCoreError.rpcFailure(message: "Attachment expired.") }
            try await service.send(
                botID: record.serviceBotID, chatID: record.bot.threadId, text: record.text, attachments: attachments, clientKey: key,
                mode: record.mode, quote: record.quotedMessage
            )
            GoatBotPendingSendTargetBridge.shared.remove(clientKey: key)
            _ = try? backend.apply(.accepted(clientKey: key), environmentID: environmentID)
            acknowledge([key], environmentID: environmentID)
            report(key, .sent)
            return true
        } catch {
            let (rejection, reason) = GoatBotFullViewModel.classifySendFailure(error)
            switch Self.failureDisposition(for: error, rejection: rejection, reason: reason) {
            case .transientDrop:
                requeueTransientDrop(
                    clientKey: key,
                    environmentID: environmentID,
                    failure: (reason ?? .connection).stored
                )
                return false
            case .ambiguousTimeout:
                _ = try? backend.apply(.failed(clientKey: key, failure: (reason ?? .unknownDelivery).stored), environmentID: environmentID)
                report(key, .failed(nil, reason))
                return false
            case .permanentEntryFailure:
                if let rejection {
                    _ = try? backend.apply(.rejected(clientKey: key, reason: rejection.stored), environmentID: environmentID)
                } else {
                    _ = try? backend.apply(.failed(clientKey: key, failure: (reason ?? .unknownDelivery).stored), environmentID: environmentID)
                }
                report(key, .failed(rejection, reason))
                return true
            }
        }
    }

    private func report(_ key: String, _ outcome: Outcome) {
        for observer in observers.values { observer(key, outcome) }
    }

    // MARK: - Files

    private static func isOnPhone(_ item: ComposerAttachmentItem) -> Bool {
        guard let url = URL(string: item.localURI), url.isFileURL else { return true }
        return FileManager.default.fileExists(atPath: url.path)
    }

    /// A name for a copy of a picked file. The person's own name can be as long as a file name may be, so only its type is kept.
    static func fileName(id: String, original: String) -> String {
        let type = (original as NSString).pathExtension
        return type.isEmpty || type.utf8.count > 16 ? id : "\(id).\(type)"
    }

    /// The composer's copies sit in a temporary folder that the system may empty.
    private func keep(_ item: ComposerAttachmentItem, for key: String) throws -> GoatBotOutboxRecord.File {
        var path = item.localURI
        if let folder, let source = URL(string: item.localURI), source.isFileURL {
            path = "files/\(key)/" + Self.fileName(id: item.id, original: source.lastPathComponent)
            let copy = folder.appendingPathComponent(path)
            // The copy under this message and this file's id is the same file, and it can be the source itself.
            if !FileManager.default.fileExists(atPath: copy.path) {
                try FileManager.default.createDirectory(at: copy.deletingLastPathComponent(), withIntermediateDirectories: true)
                try FileManager.default.copyItem(at: source, to: copy)
            }
        }
        return .init(id: item.id, name: item.fileName, mimeType: item.mimeType, sizeLabel: item.sizeLabel, path: path)
    }

    private func forget(_ key: String) {
        picked[key] = nil
        if let folder { try? FileManager.default.removeItem(at: folder.appendingPathComponent("files/\(key)")) }
    }
}

/// Ends an outbox observation when it goes away.
final class GoatBotOutboxObservation: Sendable {
    private let end: @Sendable () -> Void
    init(_ end: @escaping @Sendable () -> Void) { self.end = end }
    deinit { end() }
}

extension GoatBotRejection {
    var stored: String {
        switch self {
        case .notAccepted: "not_accepted"
        case .tooLarge: "payload_too_large"
        case .attachmentExpired: "attachment_expired"
        case .other(let reason): reason
        }
    }

    init(stored: String?) {
        self = switch stored {
        case nil, "not_accepted": .notAccepted
        case "payload_too_large": .tooLarge
        case "attachment_expired": .attachmentExpired
        case let reason?: .other(reason)
        }
    }
}

extension GoatBotFailureReason {
    private static let storedNames: [(GoatBotFailureReason, String)] = [
        (.connection, "connection"), (.preparing, "preparing"), (.provider, "provider"), (.rejected, "rejected"),
        (.unknownDelivery, "unknown_delivery"),
    ]
    var stored: String { Self.storedNames.first { $0.0 == self }?.1 ?? "unknown_delivery" }

    /// An attempt the app did not live to see the end of has no reason: nobody knows whether it arrived.
    init(stored: String?) { self = Self.storedNames.first { $0.1 == stored }?.0 ?? .unknownDelivery }
}

extension GoatBotDelivery {
    init(_ entry: GoatBotOutboxEntry, isOnline: Bool) {
        self = switch entry.state {
        case .waiting: isOnline ? .sending : .waitingForConnection
        case .sending: .sending
        case .accepted: .sent
        case .failed: .failed(rejection: nil, reason: GoatBotFailureReason(stored: entry.failure))
        case .rejected: .failed(rejection: GoatBotRejection(stored: entry.record.rejectionReason), reason: nil)
        }
    }
}
