import Foundation

/// Optional pairing extension implemented by live clients (`LiveGoatCoreClient`,
/// `DeferredLiveGoatCoreClient`, `CutoverGatedGoatCoreClient`) so `AddEnvironmentView`
/// receives the 6-digit Pen verification code as soon as `pairOpen` completes.
public protocol PenPairingLiveClient: Sendable {
    /// Pairs, and remembers how the link reached the phone. Clients without that knowledge pair as from a plain link.
    func pairPenLink(
        _ link: String,
        context: PenPairingContext,
        isCurrent: (@Sendable () -> Bool)?,
        onVerificationCode: @escaping @Sendable (String) -> Void
    ) async throws -> MachineSummary

    func pairPenLink(
        _ link: String,
        isCurrent: (@Sendable () -> Bool)?,
        onVerificationCode: @escaping @Sendable (String) -> Void
    ) async throws -> MachineSummary

    func cancelActivePenPairing()
    func waitForPendingPairingCancels() async
}

public extension PenPairingLiveClient {
    func waitForPendingPairingCancels() async {}

    func pairPenLink(
        _ link: String,
        context: PenPairingContext,
        isCurrent: (@Sendable () -> Bool)?,
        onVerificationCode: @escaping @Sendable (String) -> Void
    ) async throws -> MachineSummary {
        try await pairPenLink(link, isCurrent: isCurrent, onVerificationCode: onVerificationCode)
    }

    func pairPenLink(
        _ link: String,
        onVerificationCode: @escaping @Sendable (String) -> Void
    ) async throws -> MachineSummary {
        try await pairPenLink(link, isCurrent: nil, onVerificationCode: onVerificationCode)
    }
}

extension LiveGoatCoreClient: PenPairingLiveClient {}

extension DeferredLiveGoatCoreClient: PenPairingLiveClient {
    func pairPenLink(
        _ link: String,
        isCurrent: (@Sendable () -> Bool)?,
        onVerificationCode: @escaping @Sendable (String) -> Void
    ) async throws -> MachineSummary {
        try await pairPenLink(link, context: .link, isCurrent: isCurrent, onVerificationCode: onVerificationCode)
    }

    func pairPenLink(
        _ link: String,
        context: PenPairingContext,
        isCurrent: (@Sendable () -> Bool)?,
        onVerificationCode: @escaping @Sendable (String) -> Void
    ) async throws -> MachineSummary {
        guard !Task.isCancelled, isCurrent?() ?? true else {
            throw CancellationError()
        }
        let client = resolveForPenPairing()
        if let live = client as? any PenPairingLiveClient {
            return try await live.pairPenLink(link, context: context, isCurrent: isCurrent, onVerificationCode: onVerificationCode)
        }
        return try await client.pairMachine(input: .pairingURI(link))
    }

    func cancelActivePenPairing() {
        // Never initialize SQLite/FFI pre-cutover just to cancel a pairing that cannot be live yet.
        guard let ready = resolvedClientIfReady(),
              let live = ready as? any PenPairingLiveClient else {
            return
        }
        live.cancelActivePenPairing()
    }

    func waitForPendingPairingCancels() async {
        guard let ready = resolvedClientIfReady(),
              let live = ready as? any PenPairingLiveClient else {
            return
        }
        await live.waitForPendingPairingCancels()
    }
}

extension CutoverGatedGoatCoreClient: PenPairingLiveClient {
    public func pairPenLink(
        _ link: String,
        isCurrent: (@Sendable () -> Bool)?,
        onVerificationCode: @escaping @Sendable (String) -> Void
    ) async throws -> MachineSummary {
        try await pairPenLink(link, context: .link, isCurrent: isCurrent, onVerificationCode: onVerificationCode)
    }

    public func pairPenLink(
        _ link: String,
        context: PenPairingContext,
        isCurrent: (@Sendable () -> Bool)?,
        onVerificationCode: @escaping @Sendable (String) -> Void
    ) async throws -> MachineSummary {
        guard !Task.isCancelled, isCurrent?() ?? true else {
            throw CancellationError()
        }
        return try await gated("pairing machine") { underlying in
            guard !Task.isCancelled, isCurrent?() ?? true else {
                throw CancellationError()
            }
            if let live = underlying as? any PenPairingLiveClient {
                return try await live.pairPenLink(link, context: context, isCurrent: isCurrent, onVerificationCode: onVerificationCode)
            }
            return try await underlying.pairMachine(input: .pairingURI(link))
        }
    }

    public func cancelActivePenPairing() {
        guard cutoverGate.allowsClientStartupSync else { return }
        (underlying as? any PenPairingLiveClient)?.cancelActivePenPairing()
    }

    public func waitForPendingPairingCancels() async {
        guard cutoverGate.allowsClientStartupSync else { return }
        await (underlying as? any PenPairingLiveClient)?.waitForPendingPairingCancels()
    }
}

/// Bridges `AddEnvironmentView` / `PairingViewModel` (`PenPairingService`) onto
/// `GoatCoreClientProtocol` + `PairingLinkParser` without modifying screen logic.
@MainActor
public final class GoatCorePenPairingService: PenPairingService {
    /// Lock-backed generation shared between `@MainActor` callers and background pairing threads
    /// so supersede/cancel is visible synchronously across executors without async hops.
    private final class GenerationBox: @unchecked Sendable {
        private let lock = NSLock()
        private var current: UInt64 = 0

        func advance() -> UInt64 {
            lock.withLock {
                current &+= 1
                return current
            }
        }

        func isCurrent(_ attempt: UInt64) -> Bool {
            lock.withLock { current == attempt }
        }
    }

    private let client: any GoatCoreClientProtocol
    /// Each attempt and each cancel moves this on, and only the current attempt reports a result to the screen. On the
    /// preview/unbound path a superseded or cancelled attempt ends before `pairMachine`, so it adds no machine. On the
    /// live path the cancel also closes the attempt's host handle (`PenPairingLiveClient.cancelActivePenPairing`).
    private let generationBox = GenerationBox()
    private var activeLivePairTask: Task<MachineSummary, any Error>?
    /// The client without live Pen pairing (preview, unbound) answers at once, where a real host waits for the 6-digit
    /// confirm. The attempt waits this long first, so the next edit of the Pen field (RN `handlePenLinkChange`,
    /// `ConnectionsNewRouteScreen.tsx:649-657`, starts an attempt per edit) supersedes it before anything pairs.
    private let previewSettle: Duration
    private let live: (any PenPairingLiveClient)?
    /// True once a live cancel went out and no live attempt has started since, so the next attempt's own supersede does
    /// not close the live client again (#6755 review P2). An explicit cancel always goes out.
    private var liveCancelSent = false

    public convenience init(client: any GoatCoreClientProtocol, previewSettle: Duration = .milliseconds(800)) {
        self.init(client: client, live: nil, previewSettle: previewSettle)
    }

    /// `live` defaults to the client's own live Pen pairing, when it has one; tests pass a fake. Internal so production
    /// code cannot swap the live path.
    init(
        client: any GoatCoreClientProtocol,
        live: (any PenPairingLiveClient)?,
        previewSettle: Duration = .milliseconds(800)
    ) {
        self.client = client
        self.live = live ?? (client as? any PenPairingLiveClient)
        self.previewSettle = previewSettle
    }

    @discardableResult
    private func invalidateCurrentAttemptSynchronously(forceLiveCancel: Bool = false) -> UInt64 {
        let next = generationBox.advance()
        activeLivePairTask?.cancel()
        activeLivePairTask = nil
        if forceLiveCancel || !liveCancelSent {
            live?.cancelActivePenPairing()
            liveCancelSent = true
        }
        return next
    }

    public func pair(
        payload: String,
        onView: @escaping @MainActor (PenPairingView) -> Void
    ) async throws -> PenPairingView? {
        try await pair(payload: payload, context: .link, onView: onView)
    }

    public func pair(
        payload: String,
        context: PenPairingContext,
        onView: @escaping @MainActor (PenPairingView) -> Void
    ) async throws -> PenPairingView? {
        let attempt = invalidateCurrentAttemptSynchronously()
        let box = generationBox
        let isReplacing: Bool = {
            guard let liveClient = unwrapLiveClient(client), case .penQR(let qr) = PairingLinkParser.tryParse(payload) else { return false }
            return liveClient.directPairedMachinesSnapshot().contains { $0.penNodeID == qr.nodeID || $0.nodeId == qr.nodeID }
        }()
        onView(.dialling(replacing: isReplacing))
        onView(.requesting)
        do {
            let machine: MachineSummary
            if let live {
                liveCancelSent = false
                let task = Task {
                    try await live.pairPenLink(
                        payload,
                        context: context,
                        isCurrent: { box.isCurrent(attempt) },
                        onVerificationCode: { code in
                            Task { @MainActor in
                                guard box.isCurrent(attempt) else { return }
                                onView(.code(code))
                            }
                        }
                    )
                }
                activeLivePairTask = task
                defer {
                    if box.isCurrent(attempt) {
                        activeLivePairTask = nil
                    }
                }
                machine = try await withTaskCancellationHandler {
                    try await task.value
                } onCancel: {
                    task.cancel()
                }
            } else {
                // A cancelled task ends the attempt here; it must not fall through to pairMachine.
                do { try await Task.sleep(for: previewSettle) } catch { return nil }
                guard box.isCurrent(attempt) else { return nil }
                machine = try await client.pairMachine(input: .pairingURI(payload))
            }
            guard box.isCurrent(attempt) else { return nil }
            onView(.checking)
            return .paired(machineNodeId: machine.id)
        } catch is CancellationError {
            return nil
        } catch let failure as PenPairingFailure {
            guard box.isCurrent(attempt) else { return nil }
            throw failure
        } catch {
            guard box.isCurrent(attempt) else { return nil }
            return try Self.explain(error, payload: payload)
        }
    }

    /// What the card shows for an attempt that failed: the computer's no, or the reason with a next step. The transport's
    /// own text goes to the log only.
    private static func explain(_ error: any Error, payload: String) throws -> PenPairingView {
        if let refusal = error as? PenPairingHostRefusal { return .refused(reason: refusal.reason) }
        guard let reason = PairingFailureReason.classify(
            error, direct: directAddresses(in: payload), inviteVersion: PairingFailureReason.inviteVersion(in: payload)
        ) else {
            throw PenPairingFailure.message((error as? any LocalizedError)?.errorDescription ?? PairingFailureReason.unknown.message())
        }
        GoatCoreLog.warning("Pen pairing failed reason=\(reason.rawValue): \(DiagnosticsRedactor.redact(String(describing: error)))")
        return .notPaired(reason: reason.rawValue)
    }

    private static func directAddresses(in payload: String) -> [String] {
        guard case .penQR(let qr) = PairingLinkParser.tryParse(payload) else { return [] }
        return qr.direct
    }

    public func resume(
        nodeId: String,
        onView: @escaping @MainActor (PenPairingView) -> Void
    ) async throws -> PenPairingView? {
        let attempt = invalidateCurrentAttemptSynchronously()
        let box = generationBox
        do {
            let machine = try await client.reconnectMachine(id: nodeId)
            guard box.isCurrent(attempt) else { return nil }
            return .paired(machineNodeId: machine.id)
        } catch is CancellationError {
            return nil
        } catch let failure as PenPairingFailure {
            guard box.isCurrent(attempt) else { return nil }
            throw failure
        } catch {
            guard box.isCurrent(attempt) else { return nil }
            return try Self.explain(error, payload: "")
        }
    }

    public func cancelActivePairing(discardPending: Bool) async {
        _ = invalidateCurrentAttemptSynchronously(forceLiveCancel: true)
        await live?.waitForPendingPairingCancels()
    }

    public func discardPending(nodeId: String?) async {}

    public func identified() async throws -> PenIdentityOutcome? {
        .completed
    }

    public func pairedMachines() async throws -> [PenPairedMachine] {
        if let live = unwrapLiveClient(client) {
            let direct = live.directPairedMachinesSnapshot()
            if !direct.isEmpty { return direct }
        }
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
        let parsed: ParsedPairingInput
        do {
            parsed = try PairingLinkParser.parse(payload)
        } catch {
            throw PairingFailureReason.classify(error, direct: [], inviteVersion: PairingFailureReason.inviteVersion(in: payload)) ?? .codeDamaged
        }
        guard case .penQR(let qr) = parsed else { throw PenPairingFailure.decode(.link) }
        if let firstDirect = qr.direct.first?.trimmingCharacters(in: .whitespacesAndNewlines), !firstDirect.isEmpty {
            let candidate = firstDirect.contains("://") ? firstDirect : "http://\(firstDirect)"
            if let host = URLComponents(string: candidate)?.host, !host.isEmpty {
                return host
            }
            return firstDirect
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

    public func dependentLabels(hubEnvironmentId: String) -> [String] {
        unwrapLiveClient(client)?.dependentFleetPeerLabels(forHubEnvironmentID: hubEnvironmentId) ?? []
    }
}

func unwrapLiveClient(_ client: any GoatCoreClientProtocol) -> LiveGoatCoreClient? {
    var current: any GoatCoreClientProtocol = client
    while let gated = current as? CutoverGatedGoatCoreClient {
        guard gated.cutoverGate.allowsClientStartupSync else { return nil }
        current = gated.underlying
    }
    if let deferred = current as? DeferredLiveGoatCoreClient {
        return deferred.resolvedClientIfReady() as? LiveGoatCoreClient
    }
    return current as? LiveGoatCoreClient
}

extension PairingServices {
    /// Shipping services wired onto a live `GoatCoreClientProtocol`; stays fail-closed when unbound.
    public static func system(for client: any GoatCoreClientProtocol) -> PairingServices {
        if client is UnconfiguredGoatCoreClient {
            return .system()
        }
        return PairingServices(
            pen: GoatCorePenPairingService(client: client),
            approvalScan: PairingApprovalScan.live,
            camera: SystemPairingCameraAccess(),
            clipboard: SystemPairingClipboard(),
            hubStore: GoatCorePairingHubStore(client: client),
            isNetworkOffline: PairingNetworkMonitor.shared.isOffline,
            notifications: notificationCenter()
        )
    }
}
