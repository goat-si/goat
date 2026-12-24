import Foundation
import Observation
import SwiftUI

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
    @ObservationIgnored private var client: (any GoatCoreClientProtocol)?
    @ObservationIgnored private var onlineMachineIDs: Set<String> = []
    @ObservationIgnored private var didCheckInterrupted: Bool = false
    @ObservationIgnored private var unsubscribe: (@MainActor () -> Void)?
    @ObservationIgnored private var workerTask: Task<Void, Never>?
    @ObservationIgnored private var activeWorkerEntry: SettingsMemoryQueuedUndo?
    @ObservationIgnored private var activeWorkerID: UUID?
    /// A claimed restore's write is never cancelled (RN aborts only the status watch,
    /// InterruptedMemoryUndoNotice.tsx:47-52); a reconcile asked for meanwhile runs once the write settles.
    @ObservationIgnored private var claimedWriteInFlight = false
    @ObservationIgnored private var reconcileAfterWrite = false

    deinit {
        workerTask?.cancel()
    }

    public init(undoQueue: SettingsMemoryUndoQueue = .shared) {
        self.undoQueue = undoQueue
    }

    public func dismissAlert() {
        alert = nil
    }

    /// InterruptedMemoryUndoNotice.tsx:12-41: start app-scope launch interruption notice check
    /// and background queued-restore worker while Memory is closed.
    public func start(client: any GoatCoreClientProtocol, onlineMachineIDs: Set<String>) {
        self.client = client
        self.onlineMachineIDs = onlineMachineIDs
        if !didCheckInterrupted {
            didCheckInterrupted = true
            checkInterrupted()
        }
        unsubscribe?()
        unsubscribe = undoQueue.subscribe { [weak self] in
            self?.reconcileBackgroundWorker()
        }
        reconcileBackgroundWorker()
    }

    /// Updates connected host IDs so queued restores run as soon as their host reconnects while Memory is closed.
    public func updateOnlineMachines(_ updated: Set<String>) {
        guard onlineMachineIDs != updated else { return }
        onlineMachineIDs = updated
        reconcileBackgroundWorker()
    }

    public func stop() {
        cancelBackgroundWorker()
        unsubscribe?()
        unsubscribe = nil
        client = nil
    }

    public func waitForBackgroundWorker() async {
        await workerTask?.value
    }

    private func cancelBackgroundWorker() {
        if claimedWriteInFlight {
            reconcileAfterWrite = true
            return
        }
        workerTask?.cancel()
        workerTask = nil
        activeWorkerEntry = nil
        activeWorkerID = nil
    }

    private func reconcileBackgroundWorker() {
        if claimedWriteInFlight {
            reconcileAfterWrite = true
            return
        }
        guard let client,
              let entry = undoQueue.read(),
              !entry.failed,
              !undoQueue.hasScreen(environmentID: entry.environmentID),
              onlineMachineIDs.contains(entry.environmentID) else {
            cancelBackgroundWorker()
            return
        }
        if workerTask != nil && activeWorkerEntry == entry {
            return
        }
        cancelBackgroundWorker()
        activeWorkerEntry = entry
        let taskID = UUID()
        activeWorkerID = taskID
        workerTask = Task { [weak self] in
            guard let self else { return }
            await self.runBackgroundRestoreIfNeeded(client: client)
            if self.activeWorkerID == taskID {
                self.workerTask = nil
                self.activeWorkerEntry = nil
                self.activeWorkerID = nil
            }
            if self.reconcileAfterWrite {
                self.reconcileAfterWrite = false
                self.reconcileBackgroundWorker()
            }
        }
    }

    /// InterruptedMemoryUndoNotice.tsx:16-22: consume the previous process's persisted restore notice once.
    public func checkInterrupted() {
        do {
            if let notice = try undoQueue.takeInterrupted() {
                alert = SettingsMemoryUndoAlert(
                    title: GoatL10n.sourceText("Memory restore interrupted"),
                    message: GoatL10n.sourceText("GOAT closed before the restore of \(notice.name) was confirmed. Check \(notice.machine) and remove it again if needed.")
                )
            }
        } catch {
            alert = SettingsMemoryUndoAlert(
                title: GoatL10n.sourceText("Memory restore notice unavailable"),
                message: GoatL10n.sourceText("Could not read the interrupted restore notice. Restart GOAT to try again.")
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
            claimedWriteInFlight = true
            defer {
                claimedWriteInFlight = false
                undoQueue.release()
            }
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
                    title: GoatL10n.sourceText("Memory restore notice unavailable"),
                    message: GoatL10n.sourceText("The restore finished, but its saved notice could not be cleared. Restarting GOAT may show an outdated notice.")
                )
                return
            }
            let name = SettingsMemoryV2Helpers.fileDisplayName(for: entry.path)
            alert = SettingsMemoryUndoAlert(
                title: GoatL10n.sourceText("Memory"),
                message: isConflict
                    ? GoatL10n.sourceText("A file with that name exists again; nothing was overwritten.")
                    : GoatL10n.sourceText("Restored \(name)")
            )
        } catch is CancellationError {
            return
        } catch {
            undoQueue.fail()
            alert = SettingsMemoryUndoAlert(
                title: GoatL10n.sourceText("Memory restore interrupted"),
                message: GoatL10n.sourceText("Could not restore the file. Open Memory settings to try again.")
            )
        }
    }
}

/// App-scope modifier mirroring InterruptedMemoryUndoNotice
/// (apps/mobile/src/features/settings/InterruptedMemoryUndoNotice.tsx:12-41).
public struct SettingsMemoryUndoAppModifier: ViewModifier {
    let workspace: WorkspaceViewModel
    @State private var coordinator: SettingsMemoryUndoCoordinator

    public init(workspace: WorkspaceViewModel, undoQueue: SettingsMemoryUndoQueue = .shared) {
        self.workspace = workspace
        _coordinator = State(initialValue: SettingsMemoryUndoCoordinator(undoQueue: undoQueue))
    }

    private var onlineMachineIDs: Set<String> {
        Set((workspace.snapshot?.machines ?? [])
            .filter { $0.status == .online || $0.status == .degraded }
            .map(\.id))
    }

    public func body(content: Content) -> some View {
        content
            .onAppear {
                coordinator.start(client: workspace.client, onlineMachineIDs: onlineMachineIDs)
            }
            .onChange(of: onlineMachineIDs) { _, updated in
                coordinator.updateOnlineMachines(updated)
            }
            .onDisappear {
                coordinator.stop()
            }
            .alert(
                coordinator.alert?.title ?? "",
                isPresented: Binding(
                    get: { coordinator.alert != nil },
                    set: { if !$0 { coordinator.dismissAlert() } }
                )
            ) {
                Button(GoatL10n.sourceText("OK"), role: .cancel) { coordinator.dismissAlert() }
            } message: {
                Text(coordinator.alert?.message ?? "")
            }
    }
}

public extension View {
    /// Starts app-scope Memory undo interruption notices and background restore execution.
    func settingsMemoryUndoObserver(workspace: WorkspaceViewModel) -> some View {
        modifier(SettingsMemoryUndoAppModifier(workspace: workspace))
    }
}
