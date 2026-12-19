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
    /// Each attempt and each cancel moves this on, and only the current attempt reports a result to the screen. On the
    /// preview/unbound path a superseded or cancelled attempt ends before `pairMachine`, so it adds no machine. On the
    /// live path it is only ignored here: closing it on the wire belongs to the live client.
    private var generation: UInt64 = 0
    /// The client without live Pen pairing (preview, unbound) answers at once, where a real host waits for the 6-digit
    /// confirm. The attempt waits this long first, so the next edit of the Pen field (RN `handlePenLinkChange`,
    /// `ConnectionsNewRouteScreen.tsx:649-657`, starts an attempt per edit) supersedes it before anything pairs.
    private let previewSettle: Duration
    private let live: (any PenPairingLiveClient)?

    /// `live` defaults to the client's own live Pen pairing, when it has one; tests pass a fake.
    public init(
        client: any GoatCoreClientProtocol,
        live: (any PenPairingLiveClient)? = nil,
        previewSettle: Duration = .milliseconds(800)
    ) {
        self.client = client
        self.live = live ?? (client as? any PenPairingLiveClient)
        self.previewSettle = previewSettle
    }

    public func pair(
        payload: String,
        onView: @escaping @MainActor (PenPairingView) -> Void
    ) async throws -> PenPairingView? {
        generation &+= 1
        let attempt = generation
        onView(.dialling(replacing: false))
        onView(.requesting)
        do {
            let machine: MachineSummary
            if let live {
                machine = try await live.pairPenLink(payload) { code in
                    Task { @MainActor in
                        onView(.code(code))
                    }
                }
            } else {
                // A cancelled task ends the attempt here; it must not fall through to pairMachine.
                do { try await Task.sleep(for: previewSettle) } catch { return nil }
                guard attempt == generation else { return nil }
                machine = try await client.pairMachine(input: .pairingURI(payload))
            }
            guard attempt == generation else { return nil }
            onView(.checking)
            return .paired(machineNodeId: machine.id)
        } catch let failure as PenPairingFailure {
            throw failure
        } catch {
            guard attempt == generation else { return nil }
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
        generation &+= 1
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
