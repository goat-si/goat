import Foundation
import SwiftUI

public struct NoteDeliveryKey: Hashable, Sendable {
    public let environmentID: String
    public let path: String

    public init(environmentID: String, path: String) {
        self.environmentID = environmentID
        self.path = path
    }
}

public enum NoteDeliveryOutcome: Sendable, Equatable {
    case saved(GoatNoteDocument)
    case conflict(GoatNoteDocument)
    case failed(String)
}

@MainActor
public protocol NoteDeliveryObserving: AnyObject {
    func noteDeliveryDidSettle(_ key: NoteDeliveryKey, outcome: NoteDeliveryOutcome)
}

/// Lets one writer at a time send a note, and remembers what the worker delivered so an open editor can continue on the
/// hub's new revision (RN `outbox-controller.ts` `acknowledged`).
@MainActor
public final class NotesDeliveryCoordinator {
    public static let shared = NotesDeliveryCoordinator()

    struct Acknowledged: Equatable {
        let base: String?
        let body: String
        let status: GoatNoteStatus
        let saved: GoatNoteDocument
    }

    private struct WeakObserver {
        weak var value: (any NoteDeliveryObserving)?
    }

    private static let acknowledgedLimit = 16

    private var held: Set<NoteDeliveryKey> = []
    private var waiters: [NoteDeliveryKey: [CheckedContinuation<Void, Never>]] = [:]
    private var acknowledged: [(key: NoteDeliveryKey, value: Acknowledged)] = []
    private var observers: [WeakObserver] = []

    public init() {}

    func isDelivering(_ key: NoteDeliveryKey) -> Bool { held.contains(key) }

    func isDeliveringAny(environmentID: String) -> Bool { held.contains { $0.environmentID == environmentID } }

    func tryAcquire(_ key: NoteDeliveryKey) -> Bool { held.insert(key).inserted }

    func acquire(_ key: NoteDeliveryKey) async {
        if tryAcquire(key) { return }
        await withCheckedContinuation { waiters[key, default: []].append($0) }
    }

    /// Hands the note straight to the next waiter, so nobody else can take it in between.
    func release(_ key: NoteDeliveryKey) {
        guard var queue = waiters[key], !queue.isEmpty else {
            held.remove(key)
            return
        }
        let next = queue.removeFirst()
        waiters[key] = queue.isEmpty ? nil : queue
        next.resume()
    }

    func acknowledgedDelivery(_ key: NoteDeliveryKey) -> Acknowledged? {
        acknowledged.last(where: { $0.key == key })?.value
    }

    func recordAcknowledged(_ key: NoteDeliveryKey, _ value: Acknowledged) {
        forgetAcknowledged(key)
        acknowledged.append((key, value))
        if acknowledged.count > Self.acknowledgedLimit { acknowledged.removeFirst() }
    }

    func forgetAcknowledged(_ key: NoteDeliveryKey) {
        acknowledged.removeAll { $0.key == key }
    }

    func addObserver(_ observer: any NoteDeliveryObserving) {
        observers.removeAll { $0.value == nil }
        observers.append(WeakObserver(value: observer))
    }

    func notify(_ key: NoteDeliveryKey, outcome: NoteDeliveryOutcome) {
        for observer in observers { observer.value?.noteDeliveryDidSettle(key, outcome: outcome) }
    }
}

/// Sends note drafts saved on this phone once their hub is reachable (RN `useNotesOutboxWorker` and `flushNotes`,
/// `apps/mobile/src/features/notes/notes-state.ts:63-137`).
@MainActor
public final class NotesOutboxWorker {
    private static let workers = NSMapTable<WorkspaceViewModel, NotesOutboxWorker>.weakToStrongObjects()

    /// The one worker of a workspace, shared by every screen that mounts `notesOutboxWorker(workspace:)`.
    public static func shared(for workspace: WorkspaceViewModel) -> NotesOutboxWorker {
        if let existing = workers.object(forKey: workspace) { return existing }
        let worker = NotesOutboxWorker(client: workspace.client) { [weak workspace] in
            connectedHubs(in: workspace?.machines ?? [])
        }
        workers.setObject(worker, forKey: workspace)
        return worker
    }

    nonisolated static func connectedHubs(in machines: [MachineSummary]) -> Set<String> {
        Set(machines.filter(LibraryTabModel.isConnected).map(\.id))
    }

    private let client: any GoatCoreClientProtocol
    private let outbox: GoatNotesOutboxStore
    private let coordinator: NotesDeliveryCoordinator
    /// Nil when the caller asks for one hub on purpose; the request itself then reports that the hub is offline.
    private let connectedHubs: (@MainActor () -> Set<String>)?
    private var seenHubs: [String: NotesHubAccessState] = [:]
    private var flights: [String: Task<Void, Never>] = [:]
    private var followUps: [String: Set<String>] = [:]
    private var failures: [NoteDeliveryKey: String] = [:]
    private var hubFailures: [String: String] = [:]
    private var pendingCheck: Task<Void, Never>?

    public init(
        client: any GoatCoreClientProtocol,
        outbox: GoatNotesOutboxStore? = nil,
        coordinator: NotesDeliveryCoordinator? = nil,
        connectedHubs: (@MainActor () -> Set<String>)? = nil
    ) {
        self.client = client
        self.outbox = outbox ?? GoatNotesOutboxStore.forClient(client)
        self.coordinator = coordinator ?? .shared
        self.connectedHubs = connectedHubs
    }

    // MARK: - Triggers

    /// Foreground and first mount: tries every connected hub that has drafts.
    @discardableResult
    public func flushConnectedHubs() -> [Task<Void, Never>] {
        seenHubs = currentHubs()
        return seenHubs.keys.sorted().map(startFlush)
    }

    /// Tries only hubs that came back, or whose access changed, since the last look.
    @discardableResult
    public func connectionsDidChange() -> [Task<Void, Never>] {
        let current = currentHubs()
        let changed = current.filter { seenHubs[$0.key] != $0.value }.keys.sorted()
        seenHubs = current
        return changed.map(startFlush)
    }

    /// Workspace updates arrive many times a second while a thread streams, so they share one check a second. A machine
    /// that connects and the app returning to the foreground do not wait for it.
    func scheduleConnectionCheck() {
        guard pendingCheck == nil else { return }
        pendingCheck = Task { [weak self] in
            try? await Task.sleep(for: .seconds(1))
            self?.pendingCheck = nil
            self?.connectionsDidChange()
        }
    }

    /// Connected hubs that have drafts, with the access each one gives.
    private func currentHubs() -> [String: NotesHubAccessState] {
        guard let connected = connectedHubs?(), !connected.isEmpty,
              let drafts = try? outbox.list() else { return [:] }
        let hubs = Set(drafts.lazy.filter { !$0.isConflict }.map(\.environmentID)).intersection(connected)
        return Dictionary(uniqueKeysWithValues: hubs.map { ($0, client.notesAccessState(environmentID: $0)) })
    }

    // MARK: - Flush

    private func startFlush(_ environmentID: String) -> Task<Void, Never> {
        Task { await flush(environmentID: environmentID) }
    }

    /// Sends this hub's drafts one after another. A second call while one runs asks for one more pass and waits for it.
    /// `requestedPath` is a note the person asked to sync, which is sent even when it is still empty.
    public func flush(environmentID: String, requestedPath: String? = nil) async {
        let requested = Set([requestedPath].compactMap { $0 })
        if let running = flights[environmentID] {
            followUps[environmentID, default: []].formUnion(requested)
            await running.value
            return
        }
        let flight = Task {
            var paths = requested
            while true {
                await drain(environmentID: environmentID, requestedPaths: paths)
                guard let next = followUps.removeValue(forKey: environmentID) else { break }
                paths = next
            }
            flights[environmentID] = nil
        }
        flights[environmentID] = flight
        await flight.value
    }

    public func failureMessage(environmentID: String, path: String) -> String? {
        failures[NoteDeliveryKey(environmentID: environmentID, path: path)] ?? hubFailures[environmentID]
    }

    private func drain(environmentID: String, requestedPaths: Set<String>) async {
        failures = failures.filter { $0.key.environmentID != environmentID }
        hubFailures[environmentID] = nil
        releaseAbandonedSends(environmentID: environmentID)
        var attempted = Set<String>()
        while nextDraft(environmentID: environmentID, requestedPaths: requestedPaths, attempted: attempted) != nil {
            guard await canSend(environmentID: environmentID) else { return }
            guard let draft = nextDraft(environmentID: environmentID, requestedPaths: requestedPaths, attempted: attempted) else { return }
            attempted.insert(draft.path)
            let key = NoteDeliveryKey(environmentID: environmentID, path: draft.path)
            guard coordinator.tryAcquire(key) else { continue }
            let (outcome, hasNewerEdit) = await deliver(key)
            if case .failed(let message) = outcome { failures[key] = message }
            if hasNewerEdit { attempted.remove(draft.path) }
            coordinator.notify(key, outcome: outcome)
            coordinator.release(key)
        }
    }

    /// A row is in flight only while somebody holds its note. Any other mark belongs to a request that ended without
    /// settling, and would keep the note "still syncing" (RN \`outbox-controller.ts:162-168\`).
    private func releaseAbandonedSends(environmentID: String) {
        do {
            let sent = try outbox.list(environmentID: environmentID).filter(\.inFlight)
            guard !sent.isEmpty else { return }
            guard coordinator.isDeliveringAny(environmentID: environmentID) else {
                try outbox.releaseHostInFlight(environmentID: environmentID)
                return
            }
            for draft in sent where !coordinator.isDelivering(NoteDeliveryKey(environmentID: environmentID, path: draft.path)) {
                try outbox.releaseInFlight(environmentID: environmentID, path: draft.path)
            }
        } catch {
            hubFailures[environmentID] = error.localizedDescription
        }
    }

    private func nextDraft(environmentID: String, requestedPaths: Set<String>, attempted: Set<String>) -> GoatNoteOutboxEntry? {
        ((try? outbox.list(environmentID: environmentID)) ?? []).first { draft in
            !draft.isConflict && !draft.inFlight && !attempted.contains(draft.path)
                && !coordinator.isDelivering(NoteDeliveryKey(environmentID: environmentID, path: draft.path))
                && (!draft.isUntouchedNewNote || requestedPaths.contains(draft.path))
        }
    }

    private func isRevoked(_ environmentID: String) -> Bool {
        (try? client.isNotesEnvironmentRevoked(environmentID: environmentID)) == true
            || (try? outbox.isRevokedEnv(environmentID: environmentID)) == true
    }

    private func canSend(environmentID: String) async -> Bool {
        if let connectedHubs, !connectedHubs().contains(environmentID) { return false }
        guard !isRevoked(environmentID) else { return false }
        if client.canEditNotes(environmentID: environmentID) { return true }
        switch client.notesAccessState(environmentID: environmentID) {
        case .editable:
            return true
        case .checking:
            // Nothing asked this hub for notes since launch. Listing them settles whether it accepts edits.
            do {
                _ = try await client.loadNotesFeed(environmentID: environmentID)
            } catch {
                hubFailures[environmentID] = error.localizedDescription
                return false
            }
            return client.canEditNotes(environmentID: environmentID)
        case .hostUnsupported:
            hubFailures[environmentID] = NotesL10n.hostReadOnlyNotice()
        case .connectionReadOnly:
            hubFailures[environmentID] = NotesL10n.readOnlyConnectionNotice()
        case .offline:
            hubFailures[environmentID] = NotesL10n.hubOfflineNotice()
        }
        return false
    }

    /// Sends one draft. The caller holds the note's gate.
    private func deliver(_ key: NoteDeliveryKey) async -> (outcome: NoteDeliveryOutcome, hasNewerEdit: Bool) {
        let sent: GoatNoteOutboxEntry
        do {
            sent = try outbox.markInFlight(environmentID: key.environmentID, path: key.path)
        } catch {
            return (.failed(error.localizedDescription), false)
        }
        do {
            switch try await client.writeNote(
                environmentID: key.environmentID, path: key.path, body: sent.body, status: sent.status, baseRevision: sent.baseRevision
            ) {
            case .saved(let document):
                let remaining = try outbox.settleDelivery(of: sent, savedRevision: document.revision)
                guard let remaining else {
                    coordinator.recordAcknowledged(key, .init(base: sent.baseRevision, body: sent.body, status: sent.status, saved: document))
                    return (.saved(document), false)
                }
                return (.saved(document), !remaining.inFlight && remaining.localUpdatedAtMs > sent.localUpdatedAtMs)
            case .conflict(let current):
                try outbox.recordConflict(environmentID: key.environmentID, path: key.path, remote: current)
                return (.conflict(current), false)
            }
        } catch {
            _ = try? outbox.releaseInFlight(environmentID: key.environmentID, path: key.path, sentUpdatedAtMs: sent.localUpdatedAtMs)
            return (.failed(error.localizedDescription), false)
        }
    }
}

// MARK: - Mount point

private struct NotesOutboxWorkerModifier: ViewModifier {
    @Environment(\.scenePhase) private var scenePhase
    @State private var listener = NoteDeliveryListener()
    let workspace: WorkspaceViewModel
    let onDelivery: (@MainActor () async -> Void)?

    func body(content: Content) -> some View {
        let worker = NotesOutboxWorker.shared(for: workspace)
        content
            .onAppear {
                listener.start(onDelivery)
                worker.flushConnectedHubs()
            }
            .onDisappear { listener.stop() }
            .onChange(of: NotesOutboxWorker.connectedHubs(in: workspace.machines)) { _, _ in worker.connectionsDidChange() }
            .onChange(of: scenePhase) { _, phase in
                if phase == .active { worker.flushConnectedHubs() }
            }
            .onReceive(
                NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange)
                    .receive(on: DispatchQueue.main)
            ) { _ in worker.scheduleConnectionCheck() }
    }
}

/// Tells a mounted screen that a draft was delivered, so a list can reload.
@MainActor
private final class NoteDeliveryListener: NoteDeliveryObserving {
    private var action: (@MainActor () async -> Void)?
    private var isRegistered = false

    func start(_ action: (@MainActor () async -> Void)?) {
        self.action = action
        guard action != nil, !isRegistered else { return }
        isRegistered = true
        NotesDeliveryCoordinator.shared.addObserver(self)
    }

    func stop() { action = nil }

    func noteDeliveryDidSettle(_ key: NoteDeliveryKey, outcome: NoteDeliveryOutcome) {
        if case .failed = outcome { return }
        guard let action else { return }
        Task { await action() }
    }
}

public extension View {
    /// Sends saved note drafts when a hub reconnects and when the app returns to the foreground. Safe to mount on several
    /// screens: they share the workspace's worker. `onDelivery` runs after a draft was delivered or met a conflict.
    func notesOutboxWorker(
        workspace: WorkspaceViewModel,
        onDelivery: (@MainActor () async -> Void)? = nil
    ) -> some View {
        modifier(NotesOutboxWorkerModifier(workspace: workspace, onDelivery: onDelivery))
    }
}
