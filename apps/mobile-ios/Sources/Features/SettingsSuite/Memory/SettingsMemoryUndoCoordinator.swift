import Foundation
import Observation

/// Alert surfaced by InterruptedMemoryUndoNotice (apps/mobile/src/features/settings/InterruptedMemoryUndoNotice.tsx:12-70).
public struct SettingsMemoryUndoAlert: Equatable, Sendable {
    public let title: String
    public let message: String

    public init(title: String, message: String) {
        self.title = title
        self.message = message
    }
}

/// Coordinates startup interruption notices and background queued-restore execution
/// (apps/mobile/src/features/settings/InterruptedMemoryUndoNotice.tsx:12-70).
@Observable @MainActor
public final class SettingsMemoryUndoCoordinator {
    public private(set) var alert: SettingsMemoryUndoAlert?
    private let undoQueue: SettingsMemoryUndoQueue

    public init(undoQueue: SettingsMemoryUndoQueue = .shared) {
        self.undoQueue = undoQueue
    }

    public func dismissAlert() {
        alert = nil
    }

    /// InterruptedMemoryUndoNotice.tsx:16-22: consume the previous process's persisted restore notice once.
    public func checkInterrupted() {
        do {
            if let notice = try undoQueue.takeInterrupted() {
                alert = SettingsMemoryUndoAlert(
                    title: "Memory restore interrupted",
                    message: "GOAT closed before the restore of \(notice.name) was confirmed. Check \(notice.machine) and remove it again if needed."
                )
            }
        } catch {
            alert = SettingsMemoryUndoAlert(
                title: "Memory restore notice unavailable",
                message: "Could not read the interrupted restore notice. Restart GOAT to try again."
            )
        }
    }

    /// InterruptedMemoryUndoNotice.tsx:26-70: run a pending queued restore while the Memory screen is closed.
    public func runBackgroundRestoreIfNeeded(client: any GoatCoreClientProtocol) async {
        guard let entry = undoQueue.read(),
              !entry.failed,
              !undoQueue.hasScreen(environmentID: entry.environmentID) else { return }
        do {
            let stream = try await client.subscribeMemoryStatus(environmentID: entry.environmentID)
            var iterator = stream.makeAsyncIterator()
            guard let status = try await iterator.next() else { return }
            guard !Task.isCancelled,
                  undoQueue.read() == entry,
                  !undoQueue.hasScreen(environmentID: entry.environmentID),
                  undoQueue.claim() else { return }
            defer { undoQueue.release() }
            if status.deviceId != entry.deviceID {
                try? undoQueue.clear()
                return
            }
            var isConflict = false
            do {
                _ = try await client.writeMemoryFile(
                    environmentID: entry.environmentID,
                    path: entry.path,
                    content: entry.content,
                    baseRevision: ""
                )
            } catch let core as GoatCoreError {
                if case .rpcFailure(let msg) = core, msg.localizedCaseInsensitiveContains("conflict") {
                    isConflict = true
                } else {
                    throw core
                }
            }
            do {
                try undoQueue.clear()
            } catch {
                undoQueue.forget()
                alert = SettingsMemoryUndoAlert(
                    title: "Memory restore notice unavailable",
                    message: "The restore finished, but its saved notice could not be cleared. Restarting GOAT may show an outdated notice."
                )
                return
            }
            let name = SettingsMemoryV2Helpers.fileDisplayName(for: entry.path)
            alert = SettingsMemoryUndoAlert(
                title: "Memory",
                message: isConflict
                    ? "A file with that name exists again; nothing was overwritten."
                    : "Restored \(name)"
            )
        } catch is CancellationError {
            return
        } catch {
            undoQueue.fail()
            alert = SettingsMemoryUndoAlert(
                title: "Memory restore interrupted",
                message: "Could not restore the file. Open Memory settings to try again."
            )
        }
    }
}
