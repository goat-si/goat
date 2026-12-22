import Foundation
import Observation

/// Account deletion progress shared by the Account and Delete account pages, kept per computer. The Delete page is
/// popped when it finishes, and a person may leave it while the request still runs, so neither page can own it.
@Observable
@MainActor
public final class SettingsAccountDeletionStore {
    struct Progress: Equatable {
        var steps: [SettingsAccountStep] = []
        var inFlight = false
        var error: String?
    }

    private var progressByMachine: [String: Progress] = [:]
    private var noticeByMachine: [String: SettingsAccountDeletedNotice] = [:]
    /// Delete requests this phone is still waiting on. The computer's status cannot end these.
    @ObservationIgnored private var openRequests: Set<String> = []

    /// The open Account page of each computer, told when a deletion ended so it reads the status again.
    @ObservationIgnored private var onSettled: [String: @MainActor () -> Void] = [:]

    public init() {}

    func whenSettled(_ machineID: String, _ action: @escaping @MainActor () -> Void) { onSettled[machineID] = action }

    func progress(for machineID: String) -> Progress { progressByMachine[machineID] ?? Progress() }
    func notice(for machineID: String) -> SettingsAccountDeletedNotice? { noticeByMachine[machineID] }

    func setProgress(_ progress: Progress, for machineID: String) { progressByMachine[machineID] = progress }

    func hasOpenRequest(_ machineID: String) -> Bool { openRequests.contains(machineID) }

    func beginRequest(_ machineID: String) {
        openRequests.insert(machineID)
        noticeByMachine[machineID] = nil
        progressByMachine[machineID] = Progress(inFlight: true)
    }

    func finishRequest(_ machineID: String, outcome: SettingsAccountDeleteOutcome) {
        openRequests.remove(machineID)
        progressByMachine[machineID] = Progress(
            steps: outcome.steps,
            inFlight: outcome.inFlight && !outcome.deleted,
            error: outcome.deleted ? nil : outcome.message
        )
        // A finished deletion settles in `complete`, once its notice is here.
        if !outcome.deleted { onSettled[machineID]?() }
    }

    /// The request was refused or lost before a deletion report arrived; the next status read tells what is pending.
    func failRequest(_ machineID: String) {
        openRequests.remove(machineID)
        progressByMachine[machineID] = nil
        onSettled[machineID]?()
    }

    func complete(_ machineID: String, notice: SettingsAccountDeletedNotice) {
        noticeByMachine[machineID] = notice
        var next = progress(for: machineID)
        next.inFlight = false
        next.error = nil
        if !notice.partialWarnings.isEmpty { next.steps = notice.partialWarnings }
        progressByMachine[machineID] = next
        onSettled[machineID]?()
    }

    func setMeshStillBound(_ bound: Bool, for machineID: String) {
        noticeByMachine[machineID]?.meshStillBound = bound
    }

    /// Applies a status the computer reported. It ends a recorded in-flight state unless a request is still open here.
    func reconcile(_ machineID: String, status: SettingsAccountStatus) {
        guard !hasOpenRequest(machineID) else { return }
        if status.authenticated { noticeByMachine[machineID] = nil }
        guard status.deletionPending || status.pendingDeletionInFlight else {
            guard noticeByMachine[machineID] == nil else {
                progressByMachine[machineID]?.inFlight = false
                progressByMachine[machineID]?.error = nil
                return
            }
            progressByMachine[machineID] = nil
            return
        }
        guard var next = progressByMachine[machineID] else { return }
        next.inFlight = status.pendingDeletionInFlight
        // The computer's own step list is newer than the one recorded here.
        if !status.pendingDeletionSteps.isEmpty { next.steps = status.pendingDeletionSteps }
        if let error = status.pendingDeletionError { next.error = error }
        progressByMachine[machineID] = next
    }
}

/// The account service the Delete account page uses: it records every deletion result and status in the shared store.
@MainActor
final class SettingsAccountDeletionRecordingService: SettingsAccountServing {
    private let base: any SettingsAccountServing
    private let store: SettingsAccountDeletionStore

    init(base: any SettingsAccountServing, store: SettingsAccountDeletionStore) {
        self.base = base
        self.store = store
    }

    func deleteAccount(machineID: String, phrase: String, email: String?) async throws -> SettingsAccountDeleteOutcome {
        // The Delete page is rebuilt on every visit, so only the store knows that a delete is already running.
        guard !store.hasOpenRequest(machineID) else {
            throw GoatCoreError.rpcFailure(message: SettingsAccountCopy.stillFinishing)
        }
        store.beginRequest(machineID)
        do {
            let outcome = try await base.deleteAccount(machineID: machineID, phrase: phrase, email: email)
            store.finishRequest(machineID, outcome: outcome)
            return outcome
        } catch {
            store.failRequest(machineID)
            throw error
        }
    }

    func loadStatus(machineID: String) async throws -> SettingsAccountStatus {
        let status = try await base.loadStatus(machineID: machineID)
        store.reconcile(machineID, status: status)
        return status
    }

    func logout(machineID: String) async throws -> SettingsAccountStatus { try await base.logout(machineID: machineID) }
    func unbind(machineID: String) async throws -> SettingsAccountStatus { try await base.unbind(machineID: machineID) }
    func loadWebSessions(machineID: String) async throws -> SettingsWebSessionsState {
        try await base.loadWebSessions(machineID: machineID)
    }
    func revokeWebSession(machineID: String, sessionID: String) async throws -> SettingsWebSessionRevokeResult {
        try await base.revokeWebSession(machineID: machineID, sessionID: sessionID)
    }
    func revokeAllWebSessions(machineID: String) async throws -> SettingsWebSessionRevokeResult {
        try await base.revokeAllWebSessions(machineID: machineID)
    }
    func loadMeshDevices(machineID: String) async throws -> [SettingsMeshDevice] {
        try await base.loadMeshDevices(machineID: machineID)
    }
    func revokeMeshDevice(machineID: String, deviceID: String) async throws {
        try await base.revokeMeshDevice(machineID: machineID, deviceID: deviceID)
    }
}
