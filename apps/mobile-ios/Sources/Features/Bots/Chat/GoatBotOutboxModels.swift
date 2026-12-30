import Foundation

/// One message a bot has not accepted yet, in the shape the Rust core stores (bot_session/outbox.rs). The core keeps the
/// fields it does not know, so this phone's own ones come back after a restart.
struct GoatBotOutboxRecord: Codable, Equatable, Sendable {
    struct Home: Codable, Equatable, Sendable {
        let environmentId: String
        let threadId: String
    }
    struct File: Codable, Equatable, Sendable {
        let id: String
        let name: String
        let mimeType: String
        let sizeLabel: String
        /// A copy inside the outbox's folder, or the picked file's own address while there is no folder.
        let path: String
    }
    struct Address: Codable, Equatable, Sendable {
        let botID: String
        let name: String
    }
    enum Status: String, Codable, Sendable { case waiting, failed, rejected }

    /// The idempotency key of every attempt, and the id of the message's row.
    let clientKey: String
    let text: String
    var attachments: [File] = []
    let createdAt: String
    let bot: Home
    var status: Status = .waiting
    var rejectionReason: String?
    /// The bot as the service names it.
    let serviceBotID: String
    var mode: String?
    /// Set when the message is addressed to another bot with @.
    var addressedBot: Address?
    /// The message this one quotes. How it goes to the computer is decided at the first send (`GoatQuotedSendForms`).
    var quotedMessage: GoatQuotedMessage?
}

struct GoatBotOutboxEntry: Codable, Equatable, Sendable {
    enum State: String, Codable, Sendable { case waiting, sending, accepted, failed, rejected }
    var state: State
    var failure: String?
    var record: GoatBotOutboxRecord
}

struct GoatBotOutboxView: Codable, Equatable, Sendable {
    /// Send this now, once. The attempt is already stored.
    var send: GoatBotOutboxRecord?
    var entries: [GoatBotOutboxEntry]
}

/// The events of the core's outbox that a chat uses.
enum GoatBotOutboxEvent: Encodable, Equatable, Sendable {
    case submit(GoatBotOutboxRecord)
    case beginNext(threadID: String)
    case accepted(clientKey: String)
    case rejected(clientKey: String, reason: String)
    case failed(clientKey: String, failure: String)
    case retry(clientKey: String)
    case discard(clientKey: String)
    case acknowledge(keys: [String])
    case restore([GoatBotOutboxRecord])

    private enum Key: String, CodingKey { case kind, record, threadId, clientKey, requestKey, reason, failure, keys, records }

    func encode(to encoder: any Encoder) throws {
        var json = encoder.container(keyedBy: Key.self)
        switch self {
        case .submit(let record):
            try json.encode("submit", forKey: .kind)
            try json.encode(record, forKey: .record)
        case .beginNext(let threadID):
            try json.encode("begin_next", forKey: .kind)
            try json.encode(threadID, forKey: .threadId)
        case .accepted(let key):
            try json.encode("accepted", forKey: .kind)
            try json.encode(key, forKey: .clientKey)
            // The client key is the request id of every attempt.
            try json.encode(key, forKey: .requestKey)
        case .rejected(let key, let reason):
            try json.encode("rejected", forKey: .kind)
            try json.encode(key, forKey: .clientKey)
            try json.encode(reason, forKey: .reason)
        case .failed(let key, let failure):
            try json.encode("failed", forKey: .kind)
            try json.encode(key, forKey: .clientKey)
            try json.encode(failure, forKey: .failure)
        case .retry(let key):
            try json.encode("retry", forKey: .kind)
            try json.encode(key, forKey: .clientKey)
        case .discard(let key):
            try json.encode("discard", forKey: .kind)
            try json.encode(key, forKey: .clientKey)
        case .acknowledge(let keys):
            try json.encode("acknowledge", forKey: .kind)
            try json.encode(keys, forKey: .keys)
        case .restore(let records):
            try json.encode("restore", forKey: .kind)
            try json.encode(records, forKey: .records)
        }
    }
}

/// Where unsent bot messages are kept. The rule both stores follow: an attempt is stored as failed before it is sent, so
/// an app killed on the way offers Retry and never sends the message a second time by itself.
protocol GoatBotOutboxBackend: Sendable {
    func apply(_ event: GoatBotOutboxEvent, environmentID: String) throws -> GoatBotOutboxView
    func view(environmentID: String) throws -> GoatBotOutboxView
}

/// The outbox of a build without the Rust core: one JSON file per computer, or memory alone without a folder.
final class GoatBotOutboxFileBackend: GoatBotOutboxBackend, @unchecked Sendable {
    private let folder: URL?
    private let lock = NSLock()
    private var entriesByEnvironment: [String: [GoatBotOutboxEntry]] = [:]

    init(folder: URL?) { self.folder = folder }

    func view(environmentID: String) throws -> GoatBotOutboxView {
        try lock.withLock { GoatBotOutboxView(entries: try load(environmentID)) }
    }

    /// Atomically returns a transiently dropped `.sending` head entry back to `.waiting` in place,
    /// preserving exact FIFO order without discarding or mutating any queued messages behind it.
    func requeueInPlace(clientKey: String, environmentID: String) throws -> Bool {
        try lock.withLock {
            var entries = try load(environmentID)
            guard let index = entries.firstIndex(where: { $0.record.clientKey == clientKey && $0.state == .sending }) else {
                return false
            }
            entries[index].state = .waiting
            entries[index].failure = nil
            entries[index].record.status = .waiting
            try store(entries, environmentID)
            entriesByEnvironment[environmentID] = entries
            return true
        }
    }

    func apply(_ event: GoatBotOutboxEvent, environmentID: String) throws -> GoatBotOutboxView {
        try lock.withLock {
            let before = try load(environmentID)
            var entries = before
            var send: GoatBotOutboxRecord?
            func change(_ key: String, from states: [GoatBotOutboxEntry.State], _ edit: (inout GoatBotOutboxEntry) -> Void) {
                guard let index = entries.firstIndex(where: { $0.record.clientKey == key && states.contains($0.state) }) else { return }
                edit(&entries[index])
            }
            switch event {
            case .submit(let record):
                if !entries.contains(where: { $0.record.clientKey == record.clientKey }) { entries.append(Self.entry(record)) }
            case .beginNext(let threadID):
                let mine = entries.indices.filter { entries[$0].record.bot.threadId == threadID }
                if !mine.contains(where: { entries[$0].state == .sending }), let next = mine.first(where: { entries[$0].state == .waiting }) {
                    entries[next].state = .sending
                    entries[next].record.status = .failed
                    send = entries[next].record
                }
            case .accepted(let key):
                entries.removeAll { $0.record.clientKey == key }
            case .rejected(let key, let reason):
                change(key, from: [.sending, .failed]) {
                    $0.state = .rejected
                    $0.record.status = .rejected
                    $0.record.rejectionReason = reason
                }
            case .failed(let key, let failure):
                change(key, from: [.sending]) {
                    $0.state = .failed
                    $0.failure = failure
                }
            case .retry(let key):
                // It goes to the end of the queue. One that still waits keeps its place.
                if let index = entries.firstIndex(where: { $0.record.clientKey == key && $0.state == .failed }) {
                    var entry = entries.remove(at: index)
                    entry.state = .waiting
                    entry.failure = nil
                    entry.record.status = .waiting
                    entries.append(entry)
                }
            case .discard(let key):
                entries.removeAll { $0.record.clientKey == key && $0.state != .sending }
            case .acknowledge(let keys):
                entries.removeAll { keys.contains($0.record.clientKey) }
            case .restore(let records):
                let known = Set(entries.map(\.record.clientKey))
                entries.insert(contentsOf: records.filter { !known.contains($0.clientKey) }.map(Self.entry), at: 0)
            }
            if entries != before {
                do {
                    try store(entries, environmentID)
                } catch {
                    // What became of an attempt has already happened, so it counts without being saved (the core's rule too).
                    // The file still holds the message as failed, so a restart offers Retry.
                    switch event {
                    case .accepted, .rejected, .failed: GoatCoreLog.error("Bot outbox could not save a result: \(error)")
                    default: throw error
                    }
                }
            }
            entriesByEnvironment[environmentID] = entries
            return GoatBotOutboxView(send: send, entries: entries)
        }
    }

    private static func entry(_ record: GoatBotOutboxRecord) -> GoatBotOutboxEntry {
        let state: GoatBotOutboxEntry.State = switch record.status {
        case .waiting: .waiting
        case .failed: .failed
        case .rejected: .rejected
        }
        return GoatBotOutboxEntry(state: state, record: record)
    }

    private func file(_ environmentID: String) -> URL? {
        folder?.appendingPathComponent((environmentID.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? "computer") + ".json")
    }

    private func load(_ environmentID: String) throws -> [GoatBotOutboxEntry] {
        if let entries = entriesByEnvironment[environmentID] { return entries }
        guard let file = file(environmentID), FileManager.default.fileExists(atPath: file.path) else { return [] }
        let entries = try JSONDecoder().decode([GoatBotOutboxRecord].self, from: Data(contentsOf: file)).map(Self.entry)
        entriesByEnvironment[environmentID] = entries
        return entries
    }

    private func store(_ entries: [GoatBotOutboxEntry], _ environmentID: String) throws {
        guard let folder, let file = file(environmentID) else { return }
        guard !entries.isEmpty else {
            if FileManager.default.fileExists(atPath: file.path) { try FileManager.default.removeItem(at: file) }
            return
        }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try JSONEncoder().encode(entries.map(\.record)).write(to: file, options: .atomic)
    }
}

#if canImport(GoatClientCore)
import GoatClientCore

/// The core's outbox in the shared shell-store.sqlite. Messages an earlier build kept in files move over on first use.
final class RustGoatBotOutboxBackend: GoatBotOutboxBackend, @unchecked Sendable {
    private let handle: BotSessionStoreHandle
    private let files: GoatBotOutboxFileBackend
    private let lock = NSLock()
    private var movedOver: Set<String> = []

    init(shellCache: CacheShellHandle, files: GoatBotOutboxFileBackend) {
        handle = BotSessionStoreHandle.openWithShellCache(shellCache: shellCache)
        self.files = files
    }

    func view(environmentID: String) throws -> GoatBotOutboxView {
        try moveOver(environmentID)
        return try decode(handle.projectBotOutbox(environmentId: environmentID))
    }

    func apply(_ event: GoatBotOutboxEvent, environmentID: String) throws -> GoatBotOutboxView {
        try moveOver(environmentID)
        return try send(event, environmentID)
    }

    private func send(_ event: GoatBotOutboxEvent, _ environmentID: String) throws -> GoatBotOutboxView {
        let json = String(decoding: try JSONEncoder().encode(event), as: UTF8.self)
        return try decode(handle.applyBotOutboxEventJson(environmentId: environmentID, eventJson: json))
    }

    private func decode(_ envelope: FfiBotSessionEnvelope) throws -> GoatBotOutboxView {
        try JSONDecoder().decode(GoatBotOutboxView.self, from: Data(envelope.payloadJson.utf8))
    }

    private func moveOver(_ environmentID: String) throws {
        guard lock.withLock({ !movedOver.contains(environmentID) }) else { return }
        let kept = try files.view(environmentID: environmentID).entries.map(\.record)
        if !kept.isEmpty {
            _ = try send(.restore(kept), environmentID)
            _ = try files.apply(.acknowledge(keys: kept.map(\.clientKey)), environmentID: environmentID)
        }
        lock.withLock { _ = movedOver.insert(environmentID) }
    }
}

extension LiveGoatCoreClient {
    func goatBotOutboxBackend(files: GoatBotOutboxFileBackend) -> (any GoatBotOutboxBackend)? {
        (bridge as? UniFFINativeClientBridge).map { RustGoatBotOutboxBackend(shellCache: $0.shellCache, files: files) }
    }
}
#endif
