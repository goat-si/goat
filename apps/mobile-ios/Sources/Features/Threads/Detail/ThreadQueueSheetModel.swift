import Foundation
import Observation

/// The messages of one thread that wait on this device, for the queue sheet.
@MainActor
@Observable
final class ThreadQueueSheetModel {
    /// Nil until the queue was read once. An empty queue is only shown after a real answer.
    private(set) var entries: [OutboxMessageEntry]?
    private(set) var isLoading = false
    private(set) var loadError: String?
    /// What went wrong with one message, shown on its row.
    private(set) var notes: [String: String] = [:]
    /// Messages with a Retry or Delete under way.
    private(set) var busyIDs: Set<String> = []
    var entryToDelete: OutboxMessageEntry?

    @ObservationIgnored private let client: any GoatCoreClientProtocol
    @ObservationIgnored private let threadID: String
    @ObservationIgnored private let machineID: String?
    @ObservationIgnored private(set) var machineName: String?
    @ObservationIgnored private var loadGeneration = 0

    init(client: any GoatCoreClientProtocol, threadID: String, machineID: String?) {
        self.client = client
        self.threadID = threadID
        self.machineID = machineID
    }

    func load() async {
        loadGeneration += 1
        let generation = loadGeneration
        isLoading = true
        defer { if generation == loadGeneration { isLoading = false } }
        do {
            let detail = try await client.loadThreadDetail(threadID: threadID, machineID: machineID)
            guard generation == loadGeneration else { return }
            machineName = detail.summary.machineName
            entries = detail.outboxEntries
            let waiting = Set(detail.outboxEntries.map(\.id))
            notes = notes.filter { waiting.contains($0.key) }
            loadError = nil
        } catch {
            guard generation == loadGeneration else { return }
            loadError = GoatCoreError.userFacingMessage(for: error)
        }
    }

    /// Sends the message now. It stays in the list until the host has it.
    func retry(_ entry: OutboxMessageEntry) async {
        guard busyIDs.insert(entry.id).inserted else { return }
        defer { busyIDs.remove(entry.id) }
        notes[entry.id] = nil
        let endDirectSend = ThreadDetailViewModel.readyLiveClient(client)?.beginDirectSend(entryID: entry.id)
        defer { endDirectSend?() }
        do {
            _ = try await client.retryOutboxMessage(entryID: entry.id)
            await load()
        } catch GoatCoreError.environmentOffline {
            notes[entry.id] = ThreadDetailCopy.queuedOffline(machineName)
        } catch {
            notes[entry.id] = GoatCoreError.userFacingMessage(for: error)
        }
    }

    func delete(_ entry: OutboxMessageEntry) async {
        guard busyIDs.insert(entry.id).inserted else { return }
        defer { busyIDs.remove(entry.id) }
        notes[entry.id] = nil
        do {
            try await client.cancelOutboxMessage(entryID: entry.id)
            await load()
        } catch {
            notes[entry.id] = GoatCoreError.userFacingMessage(for: error)
        }
    }

    func isSending(_ entry: OutboxMessageEntry) -> Bool { entry.status == .sending }
}
