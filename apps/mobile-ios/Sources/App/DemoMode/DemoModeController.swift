import Foundation
import Observation

/// Runs Demo Mode: the real shell over sample data that lives in memory, for a person without a paired computer.
///
/// The way out has a step of its own. Screens save drafts while they close, so the demo's shell is taken down first
/// (`leaving`), then `finishLeaving` drops what the shared stores hold of the sample computers and puts the storage back,
/// and only then the real shell is built again.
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
    /// The sample data of this visit. Each visit starts from a new copy.
    private(set) var client: PreviewGoatCoreClient?
    /// The real shell opens pairing once after the demo.
    private(set) var opensPairing = false
    /// A pairing link that arrived during the demo, for the real shell.
    private(set) var pendingLink: URL?

    @ObservationIgnored private let storage: DemoModeStorageGuard?
    @ObservationIgnored private let forget: @MainActor (Set<String>) async -> Void

    init(
        storage: DemoModeStorageGuard?,
        forget: @escaping @MainActor (Set<String>) async -> Void = DemoModeSharedStores.forget(machineIDs:)
    ) {
        self.storage = storage
        self.forget = forget
    }

    /// Undoes a demo that the system ended. Runs before the first screen reads anything.
    public func recoverAtLaunch() {
        guard phase == .off, let storage else { return }
        do { try storage.end() } catch { GoatCoreLog.error("Demo Mode storage could not be restored at launch: \(error)") }
    }

    /// Starts the demo. Without a copy of the storage there is no clean way out, so the demo does not start then.
    @discardableResult
    public func enter() -> Bool {
        guard phase == .off, let storage else { return false }
        do { try storage.begin() } catch {
            GoatCoreLog.error("Demo Mode did not start, the storage could not be copied: \(error)")
            return false
        }
        client = DemoModeFixtures.makeClient()
        opensPairing = false
        phase = .active
        return true
    }

    /// Leaves the demo and opens the real pairing page, with `link` when one was opened during the demo.
    public func exit(link: URL? = nil) {
        guard phase == .active else { return }
        pendingLink = link
        phase = .leaving
    }

    /// Called once the demo's shell is gone.
    func finishLeaving() async {
        guard phase == .leaving else { return }
        await forget(DemoModeFixtures.machineIDs)
        do { try storage?.end() } catch { GoatCoreLog.error("Demo Mode storage could not be restored: \(error)") }
        SettingsPreferences.app.reloadFromStorage()
        client = nil
        opensPairing = pendingLink == nil
        phase = .off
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

/// What the app's shared stores keep in memory of the sample computers. Without this a later save would write it again.
@MainActor
enum DemoModeSharedStores {
    static func forget(machineIDs: Set<String>) async {
        for id in machineIDs {
            ComposerDraftStore.live.removeDrafts(environmentID: id)
            for task in NewTaskDraftStore.live.records where task.environmentId == id { NewTaskDraftStore.live.remove(task.draftId) }
            FileDraftStore.shared.removeDrafts(environmentID: id)
            RefusedOfflineApprovalStore.shared.forget(environmentID: id)
            BotRosterDiskCache.shared.removeMachine(id)
            await BotKnownFaces.shared.removeMachine(id)
        }
        GoatBotOutbox.shared.keepOnly(paired: machineIDs)
        GoatBotOutbox.shared.keepOnly(paired: [])
        ComposerDraftStore.live.flushIfPending()
        ThreadsTabFilterStore.shared.selection = .all
        GoatMachineNameDirectory.shared.update([])
        MultiHostBadgeCoordinator.shared.reset()
    }
}
