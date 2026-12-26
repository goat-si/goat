import Foundation
import Observation

/// Runs Demo Mode: the real shell over sample data that lives in memory, for a person without a paired computer.
///
/// The way out has a step of its own. Screens save drafts while they close, so the demo's shell is taken down first
/// (`leaving`), then `finishLeaving` puts the storage back, and only when that worked the real shell is built again.
@MainActor
@Observable
public final class DemoModeController {
    public enum Phase: Equatable, Sendable {
        case off
        case active
        case leaving
    }

    public static let shared = DemoModeController(storage: .live())

    public private(set) var phase: Phase = .off
    /// The storage could not be put back. The person can try again, and the real shell waits.
    private(set) var restoreFailed = false
    /// The sample data of this visit. Each visit starts from a new copy.
    private(set) var client: PreviewGoatCoreClient?
    /// The real shell opens pairing once after the demo.
    private(set) var opensPairing = false
    /// A pairing link that arrived during the demo, for the real shell.
    private(set) var pendingLink: URL?

    @ObservationIgnored private var leavesForPairing = true
    @ObservationIgnored private let storage: DemoModeStorageGuard?
    @ObservationIgnored private let stores: DemoModeSharedStores
    @ObservationIgnored private let retryDelay: Duration
    /// Every window waits for the same run.
    @ObservationIgnored private var leaving: Task<Void, Never>?

    init(storage: DemoModeStorageGuard?, stores: DemoModeSharedStores = .live, retryDelay: Duration = .milliseconds(400)) {
        self.storage = storage
        self.stores = stores
        self.retryDelay = retryDelay
    }

    /// Undoes a demo that the system ended. Runs before the first screen reads anything.
    public func recoverAtLaunch() {
        guard phase == .off, let storage else { return }
        do { try storage.end() } catch {
            GoatCoreLog.error("Demo Mode storage could not be restored at launch: \(error)")
            // The leaving step tries again. The real shell must not start on the demo's storage.
            phase = .leaving
        }
    }

    /// Starts the demo. Without a copy of the storage there is no clean way out, so the demo does not start then.
    @discardableResult
    public func enter() -> Bool {
        guard phase == .off, let storage else { return false }
        stores.save()
        do { try storage.begin() } catch {
            GoatCoreLog.error("Demo Mode did not start, the storage could not be copied: \(error)")
            return false
        }
        client = DemoModeFixtures.makeClient()
        opensPairing = false
        leavesForPairing = true
        pendingLink = nil
        phase = .active
        return true
    }

    /// Leaves the demo and opens the real pairing page, or `link` when one was opened during the demo. A notification or a home
    /// screen action waits in its own store, so the real shell finds it there and does not open pairing over it.
    public func exit(link: URL? = nil, opensPairing: Bool = true) {
        guard phase == .active else { return }
        pendingLink = link
        leavesForPairing = opensPairing && link == nil
        phase = .leaving
    }

    /// Called once the demo's shell is gone, by every window and again by the person after a failure.
    func finishLeaving() async {
        guard phase == .leaving else { return }
        if let leaving { return await leaving.value }
        let run = Task { await restore() }
        leaving = run
        await run.value
        leaving = nil
    }

    private func restore() async {
        restoreFailed = false
        await stores.release(DemoModeFixtures.machineIDs)
        for attempt in 1...3 {
            do {
                try storage?.end()
                stores.reload()
                client = nil
                opensPairing = leavesForPairing
                phase = .off
                return
            } catch {
                GoatCoreLog.error("Demo Mode storage could not be restored, try \(attempt): \(error)")
                if attempt < 3 { try? await Task.sleep(for: retryDelay) }
            }
        }
        restoreFailed = true
    }

    func takePairingRequest() -> Bool {
        guard phase == .off else { return false }
        defer { opensPairing = false }
        return opensPairing
    }

    func takePendingLink() -> URL? {
        guard phase == .off else { return nil }
        defer { pendingLink = nil }
        return pendingLink
    }
}

/// The app's shared stores around the restore. They keep in memory what they read, so they stop writing before the files are put
/// back and read them again afterwards.
struct DemoModeSharedStores {
    /// What is only in memory yet has to be in the copy.
    var save: @MainActor () -> Void = {}
    var release: @MainActor (Set<String>) async -> Void
    var reload: @MainActor () -> Void

    static let live = DemoModeSharedStores(
        save: {
            ComposerDraftStore.live.flushAndWait()
            NewTaskDraftStore.live.flush()
            NoteTypingStore.shared.flush()
        },
        release: { machineIDs in
            ComposerDraftStore.live.pauseWrites()
            NewTaskDraftStore.live.pauseWrites()
            for id in machineIDs {
                FileDraftStore.shared.removeDrafts(environmentID: id)
                RefusedOfflineApprovalStore.shared.forget(environmentID: id)
                BotRosterDiskCache.shared.removeMachine(id)
                await BotKnownFaces.shared.removeMachine(id)
            }
            ThreadsTabFilterStore.shared.selection = .all
            GoatMachineNameDirectory.shared.update([])
            MultiHostBadgeCoordinator.shared.reset()
        },
        reload: {
            ComposerDraftStore.live.reloadAndResumeWrites()
            NewTaskDraftStore.live.reloadAndResumeWrites()
            SettingsPreferences.app.reloadFromStorage()
        }
    )
}
