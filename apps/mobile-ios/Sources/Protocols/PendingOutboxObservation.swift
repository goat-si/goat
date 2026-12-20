#if canImport(GoatClientCore)
import Foundation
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
            var changed = false
            while true {
                let batch = try handle.drainOutboxChanges(byteBudget: 256 * 1024)
                for change in batch.changes {
                    let entryID: String
                    switch change {
                    case .entryUpdated(let entry, _): entryID = entry.entryId
                    case .entryDelivered(let id, _, _, _, _), .entryCancelled(let id, _, _, _, _): entryID = id
                    }
                    if LiveGoatCoreClient.newThreadMessageID(entryID: entryID) != nil {
                        changed = true
                    }
                }
                if !batch.hasMore { break }
            }
            if changed {
                DispatchQueue.main.async {
                    NotificationCenter.default.post(name: .goatPendingOutboxDidChange, object: nil)
                }
            }
        }
    }
}
#endif
