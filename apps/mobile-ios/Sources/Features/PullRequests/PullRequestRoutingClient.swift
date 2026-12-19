import Foundation

/// Verified host and account identity reported by a pull request's origin environment
/// (RN `WS_METHODS.pullRequestsRouting`, `packages/client-runtime/src/state/pullRequestRouting.ts:288-303`).
public struct PullRequestRoutingOriginIdentity: Sendable, Equatable {
    public let provider: String
    public let host: String
    public let accountId: String
    public let projectTitle: String?
    public let workspaceRoot: String?

    public init(
        provider: String,
        host: String,
        accountId: String,
        projectTitle: String? = nil,
        workspaceRoot: String? = nil
    ) {
        self.provider = provider
        self.host = host
        self.accountId = accountId
        self.projectTitle = projectTitle
        self.workspaceRoot = workspaceRoot
    }
}

/// Verified host and account identity reported by a candidate destination environment
/// (RN `WS_METHODS.pullRequestsRoutingIdentity`, `pullRequestRouting.ts:344-360`).
public struct PullRequestRoutingAccountIdentity: Sendable, Equatable {
    public let provider: String
    public let host: String
    public let accountId: String

    public init(provider: String, host: String, accountId: String) {
        self.provider = provider
        self.host = host
        self.accountId = accountId
    }
}

/// Optional host-identity verification hook implemented by clients capable of verified cross-environment
/// pull request routing. Clients that do not conform (or report `supportsPullRequestRoutingVerification == false`)
/// fail closed to the origin environment (RN `pullRequestRouting.ts:207, 294`).
public protocol PullRequestRoutingVerifying: Sendable {
    var supportsPullRequestRoutingVerification: Bool { get }
    func loadPullRequestRoutingOrigin(target: GoatPullRequestTarget) async throws -> PullRequestRoutingOriginIdentity?
    func loadPullRequestRoutingIdentity(environmentID: String, host: String) async throws -> PullRequestRoutingAccountIdentity?
    func reportPullRequestRoutedState(target: GoatPullRequestTarget, state: PrState, isDraft: Bool) async
}

public extension PullRequestRoutingVerifying {
    var supportsPullRequestRoutingVerification: Bool { true }
}

/// Pull-request client decorator that reads `DevicePullRequestRoutingStore` before dispatching PR reads
/// and writes across paired environments, mirroring RN `packages/client-runtime/src/state/pullRequestRouting.ts`.
public final class PullRequestRoutingClient: @unchecked Sendable {
    struct RoutedReadRecord {
        let origin: String
        let reference: PullRequestReference
        var targets: Set<String>
    }

    typealias RoutedOutcome<T> = (result: T, routedFrom: (destinationID: String, identity: PullRequestRoutingOriginIdentity)?)

    private struct RoutingTimeoutError: Error {}

    /// One-shot race state between an unstructured operation task and a timeout timer so even a stuck,
    /// non-cooperative operation cannot delay timeout or caller cancellation.
    private final class TimeoutRaceState<T: Sendable>: @unchecked Sendable {
        private let lock = NSLock()
        private var continuation: CheckedContinuation<T, any Error>?
        private var earlyResult: Result<T, any Error>?
        private var settled = false
        private var opTask: Task<Void, Never>?
        private var timerTask: Task<Void, Never>?

        func attach(continuation: CheckedContinuation<T, any Error>, opTask: Task<Void, Never>, timerTask: Task<Void, Never>) {
            let immediate: Result<T, any Error>? = lock.withLock {
                if let early = earlyResult {
                    earlyResult = nil
                    return early
                }
                self.continuation = continuation
                self.opTask = opTask
                self.timerTask = timerTask
                return nil
            }
            if let immediate {
                opTask.cancel()
                timerTask.cancel()
                continuation.resume(with: immediate)
            }
        }

        func finish(_ result: Result<T, any Error>) {
            let (cont, op, timer) = lock.withLock { () -> (CheckedContinuation<T, any Error>?, Task<Void, Never>?, Task<Void, Never>?) in
                guard !settled else { return (nil, nil, nil) }
                settled = true
                let c = continuation
                continuation = nil
                if c == nil { earlyResult = result }
                let o = opTask
                opTask = nil
                let t = timerTask
                timerTask = nil
                return (c, o, t)
            }
            op?.cancel()
            timer?.cancel()
            cont?.resume(with: result)
        }
    }

    private static let maxRecordedReads = 256
    /// RN timeouts (`pullRequestRouting.ts:68-78, 204, 289, 349`): 2s identity probe, 30s read, 5s state report.
    public static let defaultProbeTimeoutNs: UInt64 = 2_000_000_000
    public static let defaultReadTimeoutNs: UInt64 = 30_000_000_000
    public static let defaultReportTimeoutNs: UInt64 = 5_000_000_000

    public let underlying: any GoatCoreClientProtocol
    private let routingStore: DevicePullRequestRoutingStore?
    private let probeTimeoutNs: UInt64
    private let readTimeoutNs: UInt64
    let reportTimeoutNs: UInt64
    private let lock = NSLock()
    private var routedReads: [String: RoutedReadRecord] = [:]
    private var routedReadOrder: [String] = []

    public init(
        underlying: any GoatCoreClientProtocol,
        routingStore: DevicePullRequestRoutingStore? = nil,
        probeTimeoutNs: UInt64 = PullRequestRoutingClient.defaultProbeTimeoutNs,
        readTimeoutNs: UInt64 = PullRequestRoutingClient.defaultReadTimeoutNs,
        reportTimeoutNs: UInt64 = PullRequestRoutingClient.defaultReportTimeoutNs
    ) {
        self.underlying = underlying
        self.routingStore = routingStore
        self.probeTimeoutNs = probeTimeoutNs
        self.readTimeoutNs = readTimeoutNs
        self.reportTimeoutNs = reportTimeoutNs
    }

    // MARK: - Routing Core (`pullRequestRouting.ts:154-420`)

    func executeRoutedRead<T: Sendable>(
        target: GoatPullRequestTarget,
        operation: @escaping @Sendable (GoatPullRequestTarget) async throws -> T
    ) async throws -> RoutedOutcome<T> {
        try Task.checkCancellation()
        guard canConsiderRouting(target: target),
              let plan = await routingPlan(for: target.environmentId, isWrite: false) else {
            return (try await operation(target), nil)
        }

        // Local origin reads try origin first (with read timeout) and fall back to verified alternatives (`pullRequestRouting.ts:408-412`).
        var originError: (any Error)?
        if plan.originIsLocal {
            try Task.checkCancellation()
            do {
                let value = try await runTimedRead(environmentID: target.environmentId) { try await operation(target) }
                return (value, nil)
            } catch {
                if error is CancellationError || Task.isCancelled { throw CancellationError() }
                originError = error
            }
        }

        guard let verifier = activeVerifier(),
              let identity = try await probeOriginIdentity(verifier: verifier, target: target) else {
            try Task.checkCancellation()
            if let originError { throw originError }
            return (try await operation(target), nil)
        }

        var lastError: (any Error)? = originError
        let candidates = plan.originIsLocal ? plan.alternatives : plan.alternatives + [target.environmentId]
        for candidateID in candidates {
            try Task.checkCancellation()
            if candidateID == target.environmentId {
                let guardedOrigin = Self.routedTarget(
                    from: target, environmentID: target.environmentId, host: identity.host, expectedAccountId: identity.accountId
                )
                do {
                    let value = try await runTimedRead(environmentID: target.environmentId) { try await operation(guardedOrigin) }
                    return (value, nil)
                } catch {
                    if error is CancellationError || Task.isCancelled { throw CancellationError() }
                    lastError = error
                    continue
                }
            }
            guard try await verifyDestination(
                originID: target.environmentId,
                destinationID: candidateID,
                isWrite: false,
                identity: identity,
                verifier: verifier
            ) else { continue }
            try Task.checkCancellation()
            let dispatched = Self.routedTarget(
                from: target, environmentID: candidateID, host: identity.host, expectedAccountId: identity.accountId
            )
            do {
                let value = try await runTimedRead(environmentID: candidateID) { try await operation(dispatched) }
                recordRoutedRead(origin: target.environmentId, target: target, host: identity.host, destinationID: candidateID)
                return (value, (candidateID, identity))
            } catch {
                if error is CancellationError || Task.isCancelled { throw CancellationError() }
                lastError = error
            }
        }

        if let lastError { throw lastError }
        try Task.checkCancellation()
        return (try await operation(target), nil)
    }

    func executeRoutedWrite<T: Sendable>(
        target: GoatPullRequestTarget,
        invalidateOnFailure: Bool = false,
        operation: @escaping @Sendable (GoatPullRequestTarget) async throws -> T
    ) async throws -> RoutedOutcome<T> {
        if invalidateOnFailure {
            do {
                let outcome = try await performRoutedWrite(target: target, operation: operation)
                await invalidateReaders(for: target)
                return outcome
            } catch {
                if !(error is CancellationError) { await invalidateReaders(for: target) }
                throw error
            }
        } else {
            let outcome = try await performRoutedWrite(target: target, operation: operation)
            await invalidateReaders(for: target)
            return outcome
        }
    }

    private func performRoutedWrite<T: Sendable>(
        target: GoatPullRequestTarget,
        operation: @escaping @Sendable (GoatPullRequestTarget) async throws -> T
    ) async throws -> RoutedOutcome<T> {
        try Task.checkCancellation()
        guard canConsiderRouting(target: target),
              let plan = await routingPlan(for: target.environmentId, isWrite: true),
              let verifier = activeVerifier(),
              let identity = try await probeOriginIdentity(verifier: verifier, target: target) else {
            try Task.checkCancellation()
            return (try await operation(target), nil)
        }

        // RN write order (`pullRequestRouting.ts:309-313`):
        // local origin -> [origin, ...local, ...remote]; remote origin -> [...local, origin, ...remote].
        let candidates: [String] = plan.originIsLocal
            ? [target.environmentId] + plan.localAlternatives + plan.remoteAlternatives
            : plan.localAlternatives + [target.environmentId] + plan.remoteAlternatives

        var lastError: (any Error)?
        for (index, candidateID) in candidates.enumerated() {
            try Task.checkCancellation()
            let isLast = index == candidates.count - 1
            if candidateID == target.environmentId {
                let guardedOrigin = Self.routedTarget(
                    from: target, environmentID: target.environmentId, host: identity.host, expectedAccountId: identity.accountId
                )
                do {
                    return (try await operation(guardedOrigin), nil)
                } catch {
                    if error is CancellationError || Task.isCancelled { throw CancellationError() }
                    if !isLast && Self.isRejectedBeforeDispatch(error) {
                        lastError = error
                        continue
                    }
                    throw error
                }
            }
            guard try await verifyDestination(
                originID: target.environmentId,
                destinationID: candidateID,
                isWrite: true,
                identity: identity,
                verifier: verifier
            ) else { continue }
            try Task.checkCancellation()
            let dispatched = Self.routedTarget(
                from: target, environmentID: candidateID, host: identity.host, expectedAccountId: identity.accountId
            )
            do {
                let value = try await operation(dispatched)
                recordRoutedRead(origin: target.environmentId, target: target, host: identity.host, destinationID: candidateID)
                return (value, (candidateID, identity))
            } catch {
                if error is CancellationError || Task.isCancelled { throw CancellationError() }
                if !isLast && Self.isRejectedBeforeDispatch(error) {
                    lastError = error
                    continue
                }
                throw error
            }
        }
        if let lastError { throw lastError }
        try Task.checkCancellation()
        return (try await operation(target), nil)
    }

    func reportRoutedStateBounded(
        verifier: any PullRequestRoutingVerifying,
        target: GoatPullRequestTarget,
        state: PrState,
        isDraft: Bool
    ) async throws {
        do {
            try await Self.withTimeout(nanoseconds: reportTimeoutNs, timeoutError: RoutingTimeoutError()) {
                await verifier.reportPullRequestRoutedState(target: target, state: state, isDraft: isDraft)
            }
        } catch is RoutingTimeoutError {
            return
        }
    }

    func isRoutingAllowed(originID: String, destinationID: String, isWrite: Bool) async -> Bool {
        guard let routingStore,
              let snapshot = try? await routingStore.routingSnapshot(),
              let origin = snapshot.first(where: { $0.machine.id == originID }),
              let destination = snapshot.first(where: { $0.machine.id == destinationID }) else {
            return false
        }
        return Self.isConnected(destination.machine)
            && Self.permits(origin.permission, isWrite: isWrite)
            && Self.permits(destination.permission, isWrite: isWrite)
    }

    func matchingRecordedReaders(origin: String, filter: PullRequestReference?) -> [(String, PullRequestReference)] {
        lock.withLock {
            var results: [String: PullRequestReference] = [:]
            for record in routedReads.values where record.origin == origin {
                if let filter, !Self.matchesReference(record.reference, filter: filter) { continue }
                for targetID in record.targets {
                    results[targetID] = record.reference
                }
            }
            return Array(results)
        }
    }

    private func activeVerifier() -> (any PullRequestRoutingVerifying)? {
        guard let verifier = underlying as? any PullRequestRoutingVerifying,
              verifier.supportsPullRequestRoutingVerification else {
            return nil
        }
        return verifier
    }

    private func probeOriginIdentity(
        verifier: any PullRequestRoutingVerifying,
        target: GoatPullRequestTarget
    ) async throws -> PullRequestRoutingOriginIdentity? {
        do {
            return try await Self.withTimeout(nanoseconds: probeTimeoutNs, timeoutError: RoutingTimeoutError()) {
                try await verifier.loadPullRequestRoutingOrigin(target: target)
            }
        } catch is CancellationError {
            throw CancellationError()
        } catch is RoutingTimeoutError {
            return nil
        } catch {
            if Task.isCancelled { throw CancellationError() }
            return nil
        }
    }

    private func probeDestinationIdentity(
        verifier: any PullRequestRoutingVerifying,
        destinationID: String,
        host: String
    ) async throws -> PullRequestRoutingAccountIdentity? {
        do {
            return try await Self.withTimeout(nanoseconds: probeTimeoutNs, timeoutError: RoutingTimeoutError()) {
                try await verifier.loadPullRequestRoutingIdentity(environmentID: destinationID, host: host)
            }
        } catch is CancellationError {
            throw CancellationError()
        } catch is RoutingTimeoutError {
            return nil
        } catch {
            if Task.isCancelled { throw CancellationError() }
            return nil
        }
    }

    private func runTimedRead<T: Sendable>(
        environmentID: String,
        operation: @escaping @Sendable () async throws -> T
    ) async throws -> T {
        try await Self.withTimeout(
            nanoseconds: readTimeoutNs,
            timeoutError: GoatCoreError.rpcFailure(message: "The environment \(environmentID) did not respond to the PR request.")
        ) {
            try await operation()
        }
    }

    private static func withTimeout<T: Sendable>(
        nanoseconds: UInt64,
        timeoutError: @autoclosure @escaping @Sendable () -> any Error,
        operation: @escaping @Sendable () async throws -> T
    ) async throws -> T {
        try Task.checkCancellation()
        let state = TimeoutRaceState<T>()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                let opTask = Task {
                    do {
                        state.finish(.success(try await operation()))
                    } catch {
                        state.finish(.failure(error))
                    }
                }
                let timerTask = Task {
                    do {
                        try await Task.sleep(nanoseconds: nanoseconds)
                        state.finish(.failure(timeoutError()))
                    } catch {
                        // Cancelled when operation finished first or caller cancelled.
                    }
                }
                state.attach(continuation: continuation, opTask: opTask, timerTask: timerTask)
            }
        } onCancel: {
            state.finish(.failure(CancellationError()))
        }
    }

    private func canConsiderRouting(target: GoatPullRequestTarget) -> Bool {
        guard routingStore != nil else { return false }
        if let threadId = target.threadId, threadId.hasPrefix("goat2-remote:") { return false }
        return true
    }

    private struct RoutingPlan {
        let originIsLocal: Bool
        let localAlternatives: [String]
        let remoteAlternatives: [String]
        var alternatives: [String] { localAlternatives + remoteAlternatives }
    }

    private func routingPlan(for originID: String, isWrite: Bool) async -> RoutingPlan? {
        guard let routingStore,
              let snapshot = try? await routingStore.routingSnapshot(),
              snapshot.count >= 2,
              let origin = snapshot.first(where: { $0.machine.id == originID }),
              Self.permits(origin.permission, isWrite: isWrite) else {
            return nil
        }
        var localAlts: [String] = []
        var remoteAlts: [String] = []
        for candidate in snapshot where candidate.machine.id != originID {
            guard Self.isConnected(candidate.machine),
                  Self.permits(candidate.permission, isWrite: isWrite) else { continue }
            if Self.isLocal(candidate.machine) {
                localAlts.append(candidate.machine.id)
            } else {
                remoteAlts.append(candidate.machine.id)
            }
        }
        guard !localAlts.isEmpty || !remoteAlts.isEmpty else { return nil }
        return RoutingPlan(
            originIsLocal: Self.isLocal(origin.machine),
            localAlternatives: localAlts,
            remoteAlternatives: remoteAlts
        )
    }

    private func verifyDestination(
        originID: String,
        destinationID: String,
        isWrite: Bool,
        identity: PullRequestRoutingOriginIdentity,
        verifier: any PullRequestRoutingVerifying
    ) async throws -> Bool {
        guard await isRoutingAllowed(originID: originID, destinationID: destinationID, isWrite: isWrite),
              let alternate = try await probeDestinationIdentity(
                  verifier: verifier,
                  destinationID: destinationID,
                  host: identity.host
              ),
              alternate.provider.lowercased() == identity.provider.lowercased(),
              alternate.host.lowercased() == identity.host.lowercased(),
              alternate.accountId == identity.accountId else {
            return false
        }
        let allowed = await isRoutingAllowed(originID: originID, destinationID: destinationID, isWrite: isWrite)
        try Task.checkCancellation()
        return allowed
    }

    private func invalidateReaders(for target: GoatPullRequestTarget) async {
        let ref = PullRequestReference(
            projectId: target.projectId,
            repository: target.repository,
            number: target.number,
            host: target.host
        )
        let matching = matchingRecordedReaders(origin: target.environmentId, filter: ref)
        guard !matching.isEmpty else { return }
        var byEnv: [String: PullRequestReference] = [target.environmentId: ref]
        for (envID, recordedRef) in matching {
            byEnv[envID] = recordedRef
        }
        for (envID, envRef) in byEnv {
            if envID != target.environmentId,
               !(await isRoutingAllowed(originID: target.environmentId, destinationID: envID, isWrite: false)) {
                continue
            }
            try? await underlying.invalidatePullRequests(environmentID: envID, reference: envRef)
        }
    }

    private func recordRoutedRead(origin: String, target: GoatPullRequestTarget, host: String, destinationID: String) {
        let key = "\(origin)|\(target.projectId)|\(host.lowercased())|\(target.repository.lowercased())|\(target.number)"
        let ref = PullRequestReference(
            projectId: target.projectId,
            repository: target.repository,
            number: target.number,
            host: host
        )
        lock.withLock {
            if var existing = routedReads[key] {
                existing.targets.insert(destinationID)
                routedReads[key] = existing
            } else {
                if routedReads.count >= Self.maxRecordedReads, let oldest = routedReadOrder.first {
                    routedReadOrder.removeFirst()
                    routedReads.removeValue(forKey: oldest)
                }
                routedReadOrder.append(key)
                routedReads[key] = RoutedReadRecord(origin: origin, reference: ref, targets: [destinationID])
            }
        }
    }

    private static func matchesReference(_ reference: PullRequestReference, filter: PullRequestReference) -> Bool {
        reference.projectId == filter.projectId
            && reference.repository.lowercased() == filter.repository.lowercased()
            && reference.number == filter.number
            && (filter.host == nil || reference.host?.lowercased() == filter.host?.lowercased())
    }

    private static func permits(_ permission: SettingsPullRequestRoutingPermission, isWrite: Bool) -> Bool {
        isWrite ? permission == .readWrite : permission != .off
    }

    private static func isConnected(_ machine: MachineSummary) -> Bool {
        machine.status == .online || machine.status == .degraded
    }

    private static func isLocal(_ machine: MachineSummary) -> Bool {
        if machine.routeKind == .directLAN { return true }
        let trimmed = machine.hostAddress.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if trimmed.hasPrefix("[::1]") { return true }
        let hostCandidate = trimmed.contains("://") ? (URL(string: trimmed)?.host?.lowercased() ?? trimmed) : trimmed
        let host = hostCandidate.split(separator: ":").first.map(String.init) ?? hostCandidate
        return host == "localhost" || host == "127.0.0.1" || host == "[::1]" || host == "::1"
    }

    /// Only errors guaranteed to fire BEFORE a write reached the remote host may fall over to another candidate.
    /// `.environmentOffline` is excluded because `LiveGoatCoreClient+Transport` can emit it on a socket drop AFTER
    /// `sendRpcRequest` already transmitted the write on the wire.
    private static func isRejectedBeforeDispatch(_ error: any Error) -> Bool {
        guard let coreError = error as? GoatCoreError else { return false }
        switch coreError {
        case .coreBindingNotAttached, .authExpired, .remoteOutdated:
            return true
        case .environmentOffline, .invalidPairingInput, .rpcFailure, .mcpAppRefused:
            return false
        }
    }

    private static func routedTarget(
        from target: GoatPullRequestTarget,
        environmentID: String,
        host: String,
        expectedAccountId: String
    ) -> GoatPullRequestTarget {
        GoatPullRequestTarget(
            environmentId: environmentID,
            projectId: target.projectId,
            repository: target.repository,
            number: target.number,
            host: host,
            threadId: target.threadId,
            navigationUrl: target.navigationUrl,
            navigationId: target.navigationId,
            expectedAccountId: expectedAccountId
        )
    }
}
