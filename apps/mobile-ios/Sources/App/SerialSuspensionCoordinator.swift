import Foundation

/// Serial-queue suspension coordinator implementing `SuspensionQuiesceTarget` for standalone builds and tests.
/// Mirrors `NativeSuspension` + SQLite `0xdead10cc` hardening:
/// - `willResignActive` -> `pauseWrites()`
/// - `didEnterBackground` -> lock-guarded `beginBackgroundTask` + `quiesceAndClose(gen, 1500ms)`
/// - expiration bound to `(taskID, epoch)`: immediately interrupts any blocked drain matching `epoch` off-queue
///   AND ends ONLY the originating `(taskID, epoch)` task (never an unrelated newer background epoch)
/// - `willEnterForeground` / `didBecomeActive` -> ends any open background task and enables lazy reopen
public final class SerialSuspensionCoordinator: SuspensionQuiesceTarget, @unchecked Sendable {
    private struct OpenTask {
        let id: Int
        let runner: any SuspensionBackgroundTaskRunner
        let epoch: UInt64
    }

    private let lock = NSLock()
    private let queue: DispatchQueue
    private let endQueue: DispatchQueue
    private var participants: [ObjectIdentifier: any SuspensionQuiesceParticipant] = [:]
    private var order: [ObjectIdentifier] = []
    private var state: SuspensionLifecycleState = .active
    private var backgroundEpoch: UInt64 = 0
    private var openTask: OpenTask?

    public init(
        queue: DispatchQueue = DispatchQueue(label: "si.goat.native.suspension", qos: .userInitiated),
        endQueue: DispatchQueue = .main
    ) {
        self.queue = queue
        self.endQueue = endQueue
    }

    public var currentState: SuspensionLifecycleState {
        lock.withLock { state }
    }

    public var openConnectionCount: Int {
        let snapshot = lock.withLock { snapshotLocked() }
        return snapshot.reduce(0) { $0 + $1.openConnectionCount }
    }

    public var isQuiescent: Bool {
        openConnectionCount == 0
    }

    public var hasOpenBackgroundTask: Bool {
        lock.withLock { openTask != nil }
    }

    @discardableResult
    public func register(_ participant: any SuspensionQuiesceParticipant) -> Bool {
        let id = ObjectIdentifier(participant)
        return lock.withLock {
            guard participants[id] == nil else { return false }
            switch state {
            case .active:
                break
            case .inactive:
                participant.pauseWrites()
            case .background:
                participant.quiesceAndClose(generation: backgroundEpoch, deadlineMs: 0)
            }
            participants[id] = participant
            order.append(id)
            return true
        }
    }

    @discardableResult
    public func unregister(_ participant: any SuspensionQuiesceParticipant) -> Bool {
        let id = ObjectIdentifier(participant)
        return lock.withLock {
            guard participants.removeValue(forKey: id) != nil else { return false }
            order.removeAll { $0 == id }
            return true
        }
    }

    public func afterQueuedCalls(_ work: @escaping @Sendable () -> Void) {
        queue.async(execute: work)
    }

    public func launched(inBackground: Bool) {
        lock.withLock {
            state = inBackground ? .background : .active
            if inBackground {
                backgroundEpoch &+= 1
            }
        }
    }

    public func willResignActive() {
        let current = lock.withLock { () -> [any SuspensionQuiesceParticipant] in
            if state == .active {
                state = .inactive
            }
            return snapshotLocked()
        }
        guard !current.isEmpty else { return }
        queue.async {
            for participant in current {
                participant.pauseWrites()
            }
        }
    }

    public func didEnterBackground(tasks: any SuspensionBackgroundTaskRunner, deadlineMs: Int) {
        let (epoch, current, needsTask) = lock.withLock { () -> (UInt64, [any SuspensionQuiesceParticipant], Bool) in
            state = .background
            backgroundEpoch &+= 1
            let snapshot = snapshotLocked()
            return (backgroundEpoch, snapshot, !snapshot.isEmpty && openTask == nil)
        }

        guard !current.isEmpty else { return }

        if needsTask {
            final class TaskIDBox: @unchecked Sendable {
                private let lock = NSLock()
                private var value: Int?
                func set(_ id: Int) { lock.withLock { value = id } }
                func get() -> Int? { lock.withLock { value } }
            }
            let box = TaskIDBox()
            if let taskID = tasks.begin(name: "GOAT SQLite quiesce", expiration: { [weak self] in
                self?.handleTaskExpiration(epoch: epoch, expectedTaskID: box.get())
            }) {
                box.set(taskID)
                let shouldEndImmediately = lock.withLock { () -> Bool in
                    guard state == .background, backgroundEpoch == epoch, openTask == nil else {
                        return true
                    }
                    openTask = OpenTask(id: taskID, runner: tasks, epoch: epoch)
                    return false
                }
                if shouldEndImmediately {
                    endQueue.async { tasks.end(taskID) }
                }
            }
        } else {
            lock.withLock {
                if let existing = openTask, state == .background, backgroundEpoch == epoch {
                    openTask = OpenTask(id: existing.id, runner: existing.runner, epoch: epoch)
                }
            }
        }

        queue.async { [weak self] in
            for participant in current {
                participant.quiesceAndClose(generation: epoch, deadlineMs: deadlineMs)
            }
            if current.allSatisfy({ $0.openConnectionCount == 0 }) {
                self?.endTask(matchingEpoch: epoch, expectedTaskID: nil)
            }
        }
    }

    public func backgroundTimeExpiring() {
        let (epoch, taskID) = lock.withLock { () -> (UInt64, Int?) in
            (backgroundEpoch, openTask?.id)
        }
        handleTaskExpiration(epoch: epoch, expectedTaskID: taskID)
    }

    private func handleTaskExpiration(epoch: UInt64, expectedTaskID: Int?) {
        let (current, shouldInterrupt) = lock.withLock { () -> ([any SuspensionQuiesceParticipant], Bool) in
            let matchesCurrent = (state == .background && backgroundEpoch == epoch)
            return (matchesCurrent ? snapshotLocked() : [], matchesCurrent)
        }

        if shouldInterrupt {
            for participant in current {
                participant.interruptActiveDrain(generation: epoch)
            }
        }

        endTask(matchingEpoch: epoch, expectedTaskID: expectedTaskID)

        guard shouldInterrupt else { return }
        queue.async { [weak self] in
            guard let self else { return }
            let stillSameEpoch = self.lock.withLock {
                self.state == .background && self.backgroundEpoch == epoch
            }
            guard stillSameEpoch else { return }
            for participant in current {
                participant.quiesceAndClose(generation: epoch, deadlineMs: 0)
            }
            self.endTask(matchingEpoch: epoch, expectedTaskID: expectedTaskID)
        }
    }

    public func willEnterForeground() {
        let current = lock.withLock { () -> [any SuspensionQuiesceParticipant] in
            state = .inactive
            backgroundEpoch &+= 1
            return snapshotLocked()
        }
        endTask(matchingEpoch: nil, expectedTaskID: nil)
        guard !current.isEmpty else { return }
        queue.async {
            for participant in current {
                participant.willEnterForeground()
            }
        }
    }

    public func didBecomeActive() {
        let current = lock.withLock { () -> [any SuspensionQuiesceParticipant] in
            state = .active
            return snapshotLocked()
        }
        guard !current.isEmpty else { return }
        queue.async {
            for participant in current {
                participant.didBecomeActive()
            }
        }
    }

    private func snapshotLocked() -> [any SuspensionQuiesceParticipant] {
        order.compactMap { participants[$0] }
    }

    private func endTask(matchingEpoch epoch: UInt64?, expectedTaskID: Int?) {
        let toEnd = lock.withLock { () -> OpenTask? in
            guard let existing = openTask else { return nil }
            if let epoch, existing.epoch != epoch {
                return nil
            }
            if let expectedTaskID, existing.id != expectedTaskID {
                return nil
            }
            openTask = nil
            return existing
        }
        guard let toEnd else { return }
        endQueue.async {
            toEnd.runner.end(toEnd.id)
        }
    }
}
