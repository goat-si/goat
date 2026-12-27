import Foundation

/// The messages sent from one thread screen, by the ID they left with. Each keeps its feed row, its pictures and its files from
/// the tap on Send until the host's copy is on screen.
struct ThreadSentMessages {
    struct Sent {
        let rowID: String
        /// The small copies of the photos, in the order of the attachments.
        var pictures: [Data?]
        let items: [ComposerAttachmentItem]
        /// What the message reads from this phone until the host's copy is there.
        var files: ThreadSentFiles?
    }

    static let limit = 48
    private var byRequestID: [String: Sent] = [:]
    private var order: [String] = []
    /// The log line with the request ID may lie outside a later page. The host's own ID still leads to the row then.
    private var requestIDByHostID: [String: String] = [:]

    static func requestID(ofOutboxEntry id: String) -> String? {
        id.hasPrefix("outbox-") ? String(id.dropFirst("outbox-".count)) : nil
    }

    var files: [ComposerAttachmentItem] { order.compactMap { byRequestID[$0]?.files }.flatMap(\.items) }

    mutating func add(_ requestID: String, rowID: String, pictures: [Data?] = [], files: ThreadSentFiles? = nil) {
        if byRequestID.updateValue(Sent(rowID: rowID, pictures: pictures, items: files?.items ?? [], files: files), forKey: requestID) == nil { order.append(requestID) }
        while order.count > Self.limit {
            let oldest = order.removeFirst()
            byRequestID[oldest] = nil
            requestIDByHostID = requestIDByHostID.filter { $0.value != oldest }
        }
    }

    mutating func remove(_ requestID: String) {
        byRequestID[requestID] = nil
        order.removeAll { $0 == requestID }
    }

    func knows(_ requestID: String) -> Bool { byRequestID[requestID] != nil }
    mutating func setPictures(_ pictures: [Data?], for requestID: String) { byRequestID[requestID]?.pictures = pictures }
    func files(of requestID: String) -> ThreadSentFiles? { byRequestID[requestID]?.files }
    func items(of requestID: String) -> [ComposerAttachmentItem] { byRequestID[requestID]?.items ?? [] }

    mutating func hold(_ files: ThreadSentFiles, for requestID: String) {
        guard let sent = byRequestID[requestID] else { return }
        byRequestID[requestID] = Sent(rowID: sent.rowID, pictures: sent.pictures, items: files.items, files: files)
    }

    /// The files of a message whose host copy arrived; asked once.
    mutating func takeFiles(_ requestID: String) -> ThreadSentFiles? {
        defer { byRequestID[requestID]?.files = nil }
        return byRequestID[requestID]?.files
    }

    /// The host's copy or the confirmed one, in the row and with the pictures the message had. The host may have renamed or
    /// converted a photo, so pictures go by their place.
    mutating func adopting(_ message: ThreadMessageItem) -> ThreadMessageItem {
        // A message edited while it waited left with another ID, and only the host's own ID leads back to its row.
        guard let requestID = [message.clientRequestID, requestIDByHostID[message.id]].compactMap(\.self).first(where: knows) else { return message }
        requestIDByHostID[message.id] = requestID
        return placing(message, sentAs: requestID)
    }

    /// The message in its row and with its pictures.
    func placing(_ message: ThreadMessageItem, sentAs requestID: String) -> ThreadMessageItem {
        guard let sent = byRequestID[requestID] else { return message }
        var message = message
        message.clientRequestID = requestID
        message.sentRowID = sent.rowID
        if message.attachments.count == sent.pictures.count {
            message.attachments = zip(message.attachments, sent.pictures).map { $0.showing($1) }
        }
        return message
    }
}

/// The picked files of a sent message. They are released when the host's copy is on screen, or with the screen itself.
final class ThreadSentFiles: @unchecked Sendable {
    let items: [ComposerAttachmentItem]
    private let lock = NSLock()
    private var owned: [URL]
    private var release: (@Sendable () -> Void)?

    init(items: [ComposerAttachmentItem], release: @escaping @Sendable () -> Void) {
        self.items = items
        self.owned = []
        self.release = release
    }

    /// The send was answered: these files are deleted with the hold. Before that nothing is, since the upload reads them and a
    /// message that fails or waits needs them again.
    func own(_ urls: [URL]) { lock.withLock { owned += urls } }

    /// Ends the hold on the saved copies and names the files to delete, once.
    func end() -> [URL] {
        let (urls, release) = lock.withLock { () -> ([URL], (@Sendable () -> Void)?) in
            defer { owned = []; self.release = nil }
            return (owned, self.release)
        }
        release?()
        return urls
    }

    deinit {
        let urls = end()
        guard !urls.isEmpty else { return }
        Task.detached(priority: .utility) { for url in urls { try? FileManager.default.removeItem(at: url) } }
    }
}

extension ThreadMessageItem {
    /// Both are the same message: the same ID from the host, or the same send.
    func isSameSend(as other: ThreadMessageItem) -> Bool {
        id == other.id || (clientRequestID != nil && clientRequestID == other.clientRequestID)
    }
}

extension Array where Element == ThreadMessageItem {
    /// Notes on every message the ID it was sent with.
    func markingRequests(from lines: [[String: Any]]) -> [ThreadMessageItem] {
        var requests: [String: String] = [:]
        for line in lines where line["type"] as? String == "input.accepted" {
            guard let input = line["inputId"] as? String, let request = line["clientRequestId"] as? String, !request.isEmpty else { continue }
            requests[input] = request
        }
        guard !requests.isEmpty else { return self }
        return map { message in
            guard message.role == .user, let request = requests[message.id] else { return message }
            var message = message
            message.clientRequestID = request
            return message
        }
    }
}

extension ThreadDetailViewModel {
    /// What the feed reads from this phone: files of messages that wait or were just sent.
    /// The other files are the computer's, and say so while it is offline.
    func sentAttachmentLoader(host: (any SentAttachmentLoading)?, isHostOffline: Bool = false) -> (any SentAttachmentLoading)? {
        let files = outboxEntries.flatMap(\.attachments) + sentMessages.files
        return files.isEmpty ? host : PhoneFirstAttachmentLoader(picked: files, host: host ?? (isHostOffline ? OfflineAttachmentLoader() : nil))
    }

    /// The first look of a message this screen sends: its text, its files and small copies of its photos.
    func showSentMessage(
        _ text: String, files: [ComposerAttachmentItem] = [], requestID: String, quote: GoatQuotedMessage? = nil
    ) async -> ThreadMessageItem {
        let rowID = "optimistic-\(requestID)"
        let hold = holdSentFiles(files)
        let pictures = files.isEmpty ? [] : await PhonePhotoThumbnails.shared.pictures(of: files)
        sentMessages.add(requestID, rowID: rowID, pictures: pictures, files: hold)
        var message = ThreadMessageItem(
            id: rowID, role: .user, authorLabel: "You", body: text, timestampLabel: ThreadDetailCopy.sending(), isStreaming: false,
            localTime: .sending, attachments: files.map(ThreadMessageAttachment.init(onPhone:))
        )
        message.clientRequestID = requestID
        message.quote = quote
        message = sentMessages.adopting(message)
        pendingOptimisticMessages.append(message)
        upsertMessage(message, countAsUnread: false)
        return message
    }

    /// The host took the message.
    func confirmSentMessage(_ optimistic: ThreadMessageItem, with answer: ThreadMessageItem) {
        guard let requestID = optimistic.clientRequestID else { return }
        // The host's copy of an instant ago may have ended the hold already.
        let files = sentMessages.files(of: requestID)
        let owned = takeOwnedStagedFiles(for: sentMessages.items(of: requestID))
        if let files { files.own(owned) } else { enqueueBackgroundUnlink(owned) }
        silentRefreshGeneration &+= 1
        pendingOptimisticMessages.removeAll { $0.id == optimistic.id }
        var confirmed = answer
        confirmed.clientRequestID = requestID
        confirmed = sentMessages.adopting(confirmed)
        recordSentAttachmentPreviews(from: confirmed)
        if !hostHasMessage(requestID) { recordRecentlyConfirmed(confirmed) }
        replaceOptimisticMessage(optimisticID: optimistic.id, with: confirmed)
    }

    /// The host took a message that waited. It keeps its row, and its files until the host's copy is in the feed.
    func confirmRetriedMessage(_ answer: ThreadMessageItem, entryID: String, files: [ComposerAttachmentItem]) {
        var confirmed = answer
        let requestID = ThreadSentMessages.requestID(ofOutboxEntry: entryID).flatMap { sentMessages.knows($0) ? $0 : nil }
        if let requestID {
            // Held before the outbox lets go of them.
            if let hold = holdSentFiles(files) {
                hold.own(takeOwnedStagedFiles(for: files))
                sentMessages.hold(hold, for: requestID)
            }
            confirmed.clientRequestID = requestID
            confirmed = sentMessages.adopting(confirmed)
        } else {
            deleteOwnedStagedFiles(for: files)
        }
        recordRecentlyConfirmed(confirmed)
        locallyQueuedOutboxEntries.removeAll { $0.entry.id == entryID }
        outboxEntries.removeAll { $0.id == entryID }
        guard let requestID else { return upsertMessage(confirmed, countAsUnread: false) }
        let isEchoed = hostHasMessage(requestID)
        replaceOptimisticMessage(optimisticID: ThreadQueuedMessages.messageIDPrefix + entryID, with: confirmed)
        // The host's copy came first.
        if isEchoed, case .loaded(let detail) = loadState { settleEchoedMessages(in: detail.messages) }
    }

    /// The message did not go out: its bubble goes, and nothing is deleted. One that waits in the outbox goes out later.
    func withdrawSentMessage(_ optimistic: ThreadMessageItem, waits: Bool = false) {
        if let requestID = optimistic.clientRequestID {
            if waits { _ = sentMessages.takeFiles(requestID)?.end() } else { sentMessages.remove(requestID) }
        }
        pendingOptimisticMessages.removeAll { $0.id == optimistic.id }
        removeMessage(id: optimistic.id)
    }

    /// Messages in the outbox, those of an earlier launch included, keep their pictures when the host's copy takes their place.
    func followWaitingMessages() {
        for entry in outboxEntries {
            guard let requestID = ThreadSentMessages.requestID(ofOutboxEntry: entry.id), !sentMessages.knows(requestID) else { continue }
            sentMessages.add(requestID, rowID: ThreadQueuedMessages.messageIDPrefix + entry.id)
            guard entry.attachments.contains(where: { $0.mimeType.hasPrefix("image/") }) else { continue }
            Task { [weak self] in
                let pictures = await PhonePhotoThumbnails.shared.pictures(of: entry.attachments)
                self?.sentMessages.setPictures(pictures, for: requestID)
                self?.waitingPicturesRevision += 1
            }
        }
    }

    /// Keeps the files of a message that is on its way or taken, until `settleEchoedMessages`.
    func holdSentFiles(_ attachments: [ComposerAttachmentItem]) -> ThreadSentFiles? {
        guard !attachments.isEmpty else { return nil }
        pinDraftAttachments(attachments)
        let store = draftStore, key = draftKey, ids = attachments.map(\.id)
        return ThreadSentFiles(items: attachments) {
            Task { @MainActor in store?.unpinAttachments(ids, for: key) }
        }
    }

    /// The host's copies are in the feed: the bubbles that stood for them go, and so do the files they were read from.
    func settleEchoedMessages(in messages: [ThreadMessageItem]) {
        let echoed = Set(messages.lazy.filter { $0.localTime == nil }.compactMap(\.clientRequestID))
        guard !echoed.isEmpty else { return }
        pendingOptimisticMessages.removeAll { $0.clientRequestID.map(echoed.contains) == true }
        for request in echoed {
            guard let files = sentMessages.takeFiles(request) else { continue }
            enqueueBackgroundUnlink(files.end())
        }
    }

    /// The host has this message, whatever the answer to the send says.
    func hostHasMessage(_ requestID: String) -> Bool {
        guard case .loaded(let detail) = loadState else { return false }
        return detail.messages.contains { $0.clientRequestID == requestID && $0.localTime == nil }
    }
}
