import Foundation

/// Optional pairing extension implemented by live clients (`LiveGoatCoreClient`,
/// `DeferredLiveGoatCoreClient`, `CutoverGatedGoatCoreClient`) so `AddEnvironmentView`
/// receives the 6-digit Pen verification code as soon as `pairOpen` completes.
public protocol PenPairingLiveClient: Sendable {
    func pairPenLink(
        _ link: String,
        onVerificationCode: @escaping @Sendable (String) -> Void
    ) async throws -> MachineSummary
}

extension LiveGoatCoreClient: PenPairingLiveClient {}

extension DeferredLiveGoatCoreClient: PenPairingLiveClient {
    func pairPenLink(
        _ link: String,
        onVerificationCode: @escaping @Sendable (String) -> Void
    ) async throws -> MachineSummary {
        let client = resolveForPenPairing()
        if let live = client as? any PenPairingLiveClient {
            return try await live.pairPenLink(link, onVerificationCode: onVerificationCode)
        }
        return try await client.pairMachine(input: .pairingURI(link))
    }
}

extension CutoverGatedGoatCoreClient: PenPairingLiveClient {
    public func pairPenLink(
        _ link: String,
        onVerificationCode: @escaping @Sendable (String) -> Void
    ) async throws -> MachineSummary {
        try await gated("pairing machine") { underlying in
            if let live = underlying as? any PenPairingLiveClient {
                return try await live.pairPenLink(link, onVerificationCode: onVerificationCode)
            }
            return try await underlying.pairMachine(input: .pairingURI(link))
        }
    }
}

/// Bridges `AddEnvironmentView` / `PairingViewModel` (`PenPairingService`) onto
/// `GoatCoreClientProtocol` + `PairingLinkParser` without modifying screen logic.
@MainActor
public final class GoatCorePenPairingService: PenPairingService {
    private let client: any GoatCoreClientProtocol
    private var cancelled = false

    public init(client: any GoatCoreClientProtocol) {
        self.client = client
    }

    public func pair(
        payload: String,
        onView: @escaping @MainActor (PenPairingView) -> Void
    ) async throws -> PenPairingView? {
        cancelled = false
        onView(.dialling(replacing: false))
        onView(.requesting)
        do {
            let machine: MachineSummary
            if let live = client as? any PenPairingLiveClient {
                machine = try await live.pairPenLink(payload) { code in
                    Task { @MainActor in
                        onView(.code(code))
                    }
                }
            } else {
                machine = try await client.pairMachine(input: .pairingURI(payload))
            }
            if cancelled { return nil }
            onView(.checking)
            return .paired(machineNodeId: machine.id)
        } catch let failure as PenPairingFailure {
            throw failure
        } catch {
            if cancelled { return nil }
            let detail = (error as? any LocalizedError)?.errorDescription ?? String(describing: error)
            if detail.localizedCaseInsensitiveContains("declined") || detail.localizedCaseInsensitiveContains("refused") {
                return .refused(reason: detail)
            }
            throw PenPairingFailure.message(detail)
        }
    }

    public func resume(
        nodeId: String,
        onView: @escaping @MainActor (PenPairingView) -> Void
    ) async throws -> PenPairingView? {
        let machine = try await client.reconnectMachine(id: nodeId)
        return .paired(machineNodeId: machine.id)
    }

    public func cancelActivePairing(discardPending: Bool) async {
        cancelled = true
    }

    public func discardPending(nodeId: String?) async {}

    public func identified() async throws -> PenIdentityOutcome? {
        .completed
    }

    public func pairedMachines() async throws -> [PenPairedMachine] {
        let snapshot = try await client.loadWorkspaceSnapshot()
        return snapshot.machines.map { machine in
            PenPairedMachine(
                nodeId: machine.id,
                label: machine.name,
                environmentId: machine.id,
                relayCount: 1,
                refused: false
            )
        }
    }

    public func pendingNodeIds() async -> [String] { [] }

    public func recoverMachineIdentities() async throws {}

    public func inspectInvite(payload: String) async throws -> String {
        guard case .penQR(let qr) = PairingLinkParser.tryParse(payload) else {
            throw PenPairingFailure.decode(.link)
        }
        if let firstDirect = qr.direct.first, let host = URL(string: firstDirect)?.host, !host.isEmpty {
            return host
        }
        return qr.nodeID
    }
}

/// Bridges `PairingHubStore` onto `GoatCoreClientProtocol` machine selection.
@MainActor
public final class GoatCorePairingHubStore: PairingHubStore {
    private let client: any GoatCoreClientProtocol

    public init(client: any GoatCoreClientProtocol) {
        self.client = client
    }

    public func storedHubId() async throws -> String? {
        try? await client.loadWorkspaceSnapshot().activeMachine?.id
    }

    public func remember(intent: ConnectHubIntent, pairedEnvironmentId: String) async throws {
        _ = try await client.selectMachine(id: pairedEnvironmentId)
    }

    public func dependentLabels(hubEnvironmentId: String) -> [String] { [] }
}

extension PairingServices {
    /// Shipping services wired onto a live `GoatCoreClientProtocol`; stays fail-closed when unbound.
    public static func system(for client: any GoatCoreClientProtocol) -> PairingServices {
        if client is UnconfiguredGoatCoreClient {
            return .system()
        }
        return PairingServices(
            pen: GoatCorePenPairingService(client: client),
            approvalScan: PairingApprovalScan.notWired,
            camera: SystemPairingCameraAccess(),
            clipboard: SystemPairingClipboard(),
            hubStore: GoatCorePairingHubStore(client: client),
            isNetworkOffline: PairingNetworkMonitor.shared.isOffline
        )
    }
}
