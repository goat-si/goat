import Foundation
@testable import GoatMobileiOSCore

extension MachineSummary {
    static func fixture(_ id: String) -> MachineSummary {
        MachineSummary(id: id, name: id, transportLabel: "Direct LAN", status: .online, activeThreadCount: 0)
    }
}

@MainActor
final class SpyPairingClient: PairingClient {
    var machines: [MachineSummary]
    var pairedID: String
    var error: GoatCoreError?
    var removeError: GoatCoreError?
    private(set) var pairCalls: [PairingMethodInput] = []
    private(set) var removeCalls: [String] = []

    init(machines: [MachineSummary] = [], pairedID: String = "paired", error: GoatCoreError? = nil, removeError: GoatCoreError? = nil) {
        self.machines = machines
        self.pairedID = pairedID
        self.error = error
        self.removeError = removeError
    }

    func loadMachines() async throws -> [MachineSummary] { machines }

    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        pairCalls.append(input)
        if let error { throw error }
        return .fixture(pairedID)
    }

    func removeMachine(id: String) async throws {
        removeCalls.append(id)
        if let removeError { throw removeError }
    }
}

@MainActor
final class SpyPenPairingService: PenPairingService {
    private let script: [PenPairingView]
    private let final: PenPairingView?
    private let hold: Bool
    private let error: PenPairingFailure?
    private let inviteLabel: String
    private let inviteError: Bool
    private(set) var pairCalls: [String] = []
    private(set) var resumeCalls: [String] = []
    private(set) var cancelCalls: [Bool] = []
    /// For each held attempt, whether its task was cancelled when the hold ended.
    private(set) var cancelledWhenReleased: [Bool] = []
    /// Every `cancelActivePairing` and `discardPending` call, in order.
    private(set) var cancelLog: [String] = []
    private var holdContinuation: CheckedContinuation<Void, Never>?
    private var holdingWaiters: [CheckedContinuation<Void, Never>] = []
    private var cancelWaiters: [CheckedContinuation<Void, Never>] = []
    private var cancelled = false
    /// When set, `cancelActivePairing` does not return until `releaseCancel()`.
    var holdCancel = false
    private var cancelGate: CheckedContinuation<Void, Never>?

    init(
        script: [PenPairingView] = [],
        final: PenPairingView? = nil,
        hold: Bool = false,
        error: PenPairingFailure? = nil,
        inviteLabel: String = "machine",
        inviteError: Bool = false
    ) {
        self.script = script
        self.final = final
        self.hold = hold
        self.error = error
        self.inviteLabel = inviteLabel
        self.inviteError = inviteError
    }

    func pair(payload: String, onView: @escaping @MainActor (PenPairingView) -> Void) async throws -> PenPairingView? {
        pairCalls.append(payload)
        for view in script { onView(view) }
        if hold && !cancelled {
            await withCheckedContinuation { continuation in
                holdContinuation = continuation
                holdingWaiters.forEach { $0.resume() }
                holdingWaiters.removeAll()
            }
            cancelledWhenReleased.append(Task.isCancelled)
        }
        if let error { throw error }
        return final
    }

    func resume(nodeId: String, onView: @escaping @MainActor (PenPairingView) -> Void) async throws -> PenPairingView? {
        resumeCalls.append(nodeId)
        return final
    }

    func cancelActivePairing(discardPending: Bool) async {
        cancelCalls.append(discardPending)
        cancelLog.append("cancel")
        cancelled = true
        cancelWaiters.forEach { $0.resume() }
        cancelWaiters.removeAll()
        if holdCancel {
            await withCheckedContinuation { cancelGate = $0 }
        }
        cancelLog.append("cancelled")
    }

    func releaseCancel() {
        holdCancel = false
        cancelGate?.resume()
        cancelGate = nil
    }

    func discardPending(nodeId: String?) async {
        cancelLog.append("discard")
    }
    func identified() async throws -> PenIdentityOutcome? { .completed }
    var paired: [PenPairedMachine] = []
    func pairedMachines() async throws -> [PenPairedMachine] { paired }
    func pendingNodeIds() async -> [String] { [] }
    func recoverMachineIdentities() async throws {}

    var onInspect: () -> Void = {}
    func inspectInvite(payload: String) async throws -> String {
        onInspect()
        if inviteError { throw PenPairingFailure.decode(.corrupt) }
        return inviteLabel
    }

    func waitUntilHolding() async {
        if holdContinuation != nil { return }
        await withCheckedContinuation { holdingWaiters.append($0) }
    }

    func waitForCancel() async {
        if !cancelCalls.isEmpty { return }
        await withCheckedContinuation { cancelWaiters.append($0) }
    }

    func release() {
        holdContinuation?.resume()
        holdContinuation = nil
    }
}

@MainActor
final class SpyCameraAccess: PairingCameraAccess {
    var status: CameraPermissionState
    let grantOnRequest: Bool
    let canAskAgainAfter: Bool
    let isCameraAvailable: Bool
    private(set) var requestCount = 0

    init(status: CameraPermissionState = .undetermined, grantOnRequest: Bool = true, canAskAgainAfter: Bool = true, isCameraAvailable: Bool = true) {
        self.status = status
        self.grantOnRequest = grantOnRequest
        self.canAskAgainAfter = canAskAgainAfter
        self.isCameraAvailable = isCameraAvailable
    }

    func currentStatus() -> CameraPermissionState { status }

    func requestAccess() async -> CameraPermissionResult {
        requestCount += 1
        if status == .granted || grantOnRequest {
            status = .granted
            return CameraPermissionResult(granted: true, canAskAgain: true)
        }
        status = canAskAgainAfter ? .undetermined : .denied
        return CameraPermissionResult(granted: false, canAskAgain: canAskAgainAfter)
    }
}

@MainActor
final class SpyClipboard: PairingClipboard {
    let result: PairingClipboardResult
    init(result: PairingClipboardResult = .text("")) { self.result = result }
    func readText() async -> PairingClipboardResult { result }
}

@MainActor
final class SpyHubStore: PairingHubStore {
    let storedId: String?
    let dependents: [String]
    private(set) var remembered: [String] = []

    init(storedHubId: String? = nil, dependents: [String] = []) {
        self.storedId = storedHubId
        self.dependents = dependents
    }

    var onAsk: () -> Void = {}
    func storedHubId() async throws -> String? {
        onAsk()
        return storedId
    }
    func remember(intent: ConnectHubIntent, pairedEnvironmentId: String) async throws { remembered.append(pairedEnvironmentId) }
    func dependentLabels(hubEnvironmentId: String) -> [String] { dependents }
}
