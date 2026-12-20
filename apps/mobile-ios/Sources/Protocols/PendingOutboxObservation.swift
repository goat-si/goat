import Foundation

/// Pure-Swift description of a drained outbox change, shared between the UniFFI wake listener
/// (`PendingOutboxObservation`) and macOS SwiftPM unit tests.
struct PendingOutboxDrainEvent: Sendable, Equatable {
    let entryID: String
    let environmentID: String
    let scopeID: String
}

/// Summary of a drained `ComposerOutboxHandle` batch: tracks both pending new-thread creations
/// (`new-thread-*`) and regular thread outbox entries (`outbox-*`) so both New Task pending drafts
/// and open `ThreadDetailView` screens stay in sync as Rust drains, delivers, retries, or cancels entries.
struct PendingOutboxDrainClassification: Sendable, Equatable {
    let hasNewThreadChanges: Bool
    let affectedThreadIDs: Set<String>
    let affectedRawThreadIDs: Set<String>
    let affectedEnvironmentIDs: Set<String>

    var shouldNotify: Bool {
        hasNewThreadChanges || !affectedThreadIDs.isEmpty || !affectedRawThreadIDs.isEmpty
    }

    var userInfo: [AnyHashable: Any] {
        [
            PendingOutboxNotificationKey.hasNewThreadChanges: hasNewThreadChanges,
            PendingOutboxNotificationKey.affectedThreadIDs: Array(affectedThreadIDs).sorted(),
            PendingOutboxNotificationKey.affectedRawThreadIDs: Array(affectedRawThreadIDs).sorted(),
            PendingOutboxNotificationKey.affectedEnvironmentIDs: Array(affectedEnvironmentIDs).sorted(),
        ]
    }
}

enum PendingOutboxNotificationKey {
    static let hasNewThreadChanges = "hasNewThreadChanges"
    static let affectedThreadIDs = "affectedThreadIds"
    static let affectedRawThreadIDs = "affectedRawThreadIds"
    static let affectedEnvironmentIDs = "affectedEnvironmentIds"
}

enum PendingOutboxChangeClassifier {
    static func classify(_ events: [PendingOutboxDrainEvent]) -> PendingOutboxDrainClassification {
        var hasNewThreadChanges = false
        var affectedThreadIDs: Set<String> = []
        var affectedRawThreadIDs: Set<String> = []
        var affectedEnvironmentIDs: Set<String> = []

        for event in events {
            let trimmedEnv = event.environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
            let trimmedScope = event.scopeID.trimmingCharacters(in: .whitespacesAndNewlines)
            if LiveGoatCoreClient.newThreadMessageID(entryID: event.entryID) != nil {
                hasNewThreadChanges = true
            }
            if !trimmedEnv.isEmpty {
                affectedEnvironmentIDs.insert(trimmedEnv)
            }
            if !trimmedScope.isEmpty {
                let rawScope = HostScopedThreadID.rawThreadID(from: trimmedScope)
                affectedRawThreadIDs.insert(rawScope)
                if !trimmedEnv.isEmpty {
                    affectedThreadIDs.insert(HostScopedThreadID.format(environmentID: trimmedEnv, threadID: rawScope))
                } else {
                    affectedThreadIDs.insert(trimmedScope)
                }
            }
        }
        return PendingOutboxDrainClassification(
            hasNewThreadChanges: hasNewThreadChanges,
            affectedThreadIDs: affectedThreadIDs,
            affectedRawThreadIDs: affectedRawThreadIDs,
            affectedEnvironmentIDs: affectedEnvironmentIDs
        )
    }
}

#if canImport(GoatClientCore)
import GoatClientCore

/// The composer handle has its own wake queue, separate from transport and workspace changes.
/// Outbox wakes rearm only after draining the final batch. Leave composer changes untouched.
final class PendingOutboxObservation {
    private let handle: ComposerOutboxHandle
    private let token: UInt64

    init(handle: ComposerOutboxHandle) throws {
        self.handle = handle
        token = try handle.subscribeWake(listener: Listener(handle: handle))
    }

    deinit {
        _ = handle.unsubscribeWake(subscriptionId: token)
    }

    private final class Listener: ComposerOutboxWakeListener, @unchecked Sendable {
        private weak var handle: ComposerOutboxHandle?

        init(handle: ComposerOutboxHandle) {
            self.handle = handle
        }

        func onComposerOutboxWake(signal: FfiComposerOutboxWakeSignal) throws {
            guard signal.outboxPendingChanges > 0, let handle else { return }
            var events: [PendingOutboxDrainEvent] = []
            while true {
                let batch = try handle.drainOutboxChanges(byteBudget: 256 * 1024)
                events.reserveCapacity(events.count + batch.changes.count)
                for change in batch.changes {
                    switch change {
                    case .entryUpdated(let entry, _):
                        events.append(PendingOutboxDrainEvent(
                            entryID: entry.entryId,
                            environmentID: entry.environmentId,
                            scopeID: entry.scopeId
                        ))
                    case .entryDelivered(let id, _, let envID, let scopeID, _),
                         .entryCancelled(let id, _, let envID, let scopeID, _):
                        events.append(PendingOutboxDrainEvent(
                            entryID: id,
                            environmentID: envID,
                            scopeID: scopeID
                        ))
                    }
                }
                if !batch.hasMore { break }
            }
            let classification = PendingOutboxChangeClassifier.classify(events)
            if classification.shouldNotify {
                let userInfo = classification.userInfo
                DispatchQueue.main.async {
                    NotificationCenter.default.post(
                        name: .goatPendingOutboxDidChange,
                        object: nil,
                        userInfo: userInfo
                    )
                }
            }
        }
    }
}
#endif
