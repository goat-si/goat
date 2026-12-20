import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class S12PullRequestRoutingTests: XCTestCase {
    private let suite = "s12-pr-routing-tests-\(UUID().uuidString)"
    private lazy var defaults: UserDefaults = UserDefaults(suiteName: suite)!

    override func tearDown() async throws {
        defaults.removePersistentDomain(forName: suite)
        try await super.tearDown()
    }

    @MainActor
    private final class MachineBox {
        var list: [MachineSummary]
        var armedSnapshotTrigger: Int?
        var armedSnapshotCount: Int = 0
        init(_ list: [MachineSummary]) { self.list = list }
    }

    private static func lanMachine(_ id: String, address: String = "192.168.1.42:47021", status: MachineConnectionStatus = .online) -> MachineSummary {
        MachineSummary(id: id, name: id, transportLabel: "Direct LAN", status: status, activeThreadCount: 1, routeKind: .directLAN, hostAddress: address)
    }

    private static func remoteMachine(_ id: String, address: String = "100.84.12.9:47021", status: MachineConnectionStatus = .online) -> MachineSummary {
        MachineSummary(id: id, name: id, transportLabel: "Tailscale Direct", status: status, activeThreadCount: 1, routeKind: .tailscaleDirect, hostAddress: address)
    }

    private static func sampleTarget(environmentId: String = "remote-box", threadId: String? = nil) -> GoatPullRequestTarget {
        GoatPullRequestTarget(
            environmentId: environmentId,
            projectId: "proj-goat",
            repository: "goat-si/goat",
            number: 6528,
            host: "github.com",
            threadId: threadId
        )
    }

    /// Deliberately non-cooperative gate that ignores Swift task cancellation until explicitly released,
    /// verifying that `PullRequestRoutingClient` timeouts never hang waiting on a stuck child task.
    private final class NonCooperativeGate: @unchecked Sendable {
        private let lock = NSLock()
        private var continuation: CheckedContinuation<Void, Never>?
        private var released = false

        func waitIgnoringCancellation() async {
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                let alreadyReleased = lock.withLock { () -> Bool in
                    if released { return true }
                    continuation = cont
                    return false
                }
                if alreadyReleased { cont.resume() }
            }
        }

        func release() {
            let pending = lock.withLock { () -> CheckedContinuation<Void, Never>? in
                released = true
                let c = continuation
                continuation = nil
                return c
            }
            pending?.resume()
        }
    }

    /// Spy client implementing `GoatCoreClientProtocol` and `PullRequestRoutingVerifying` to observe exact dispatch
    /// targets, identity checks, state reports, and invalidations without touching host storage.
    private final class RoutingSpyClient: GoatCoreClientProtocol, PullRequestRoutingVerifying, @unchecked Sendable {
        let base = PreviewGoatCoreClient()
        private let lock = NSLock()
        private var _detailCalls: [String] = []
        private var _detailExpectedAccounts: [String?] = []
        private var _actionCalls: [String] = []
        private var _actionExpectedAccounts: [String?] = []
        private var _guideCalls: [String] = []
        private var _invalidationCalls: [String] = []
        private var _reportedStates: [(envID: String, state: PrState, isDraft: Bool)] = []
        private var _originIdentity: PullRequestRoutingOriginIdentity? = PullRequestRoutingOriginIdentity(
            provider: "github", host: "github.com", accountId: "acct-42", projectTitle: "Origin Goat"
        )
        private var _identitiesByEnv: [String: PullRequestRoutingAccountIdentity] = [
            "local-mac": PullRequestRoutingAccountIdentity(provider: "github", host: "github.com", accountId: "acct-42"),
            "remote-box": PullRequestRoutingAccountIdentity(provider: "github", host: "github.com", accountId: "acct-42"),
        ]
        private var _failDetailEnvs: Set<String> = []
        private var _failActionByEnv: [String: any Error] = [:]
        private var _hangDetailGates: [String: NonCooperativeGate] = [:]
        private var _hangProbeGates: [String: NonCooperativeGate] = [:]
        private var _hangReportGate: NonCooperativeGate?
        private var _probeStartedContinuation: CheckedContinuation<Void, Never>?
        private var _probeStarted = false

        var detailCalls: [String] { lock.withLock { _detailCalls } }
        var detailExpectedAccounts: [String?] { lock.withLock { _detailExpectedAccounts } }
        var actionCalls: [String] { lock.withLock { _actionCalls } }
        var actionExpectedAccounts: [String?] { lock.withLock { _actionExpectedAccounts } }
        var guideCalls: [String] { lock.withLock { _guideCalls } }
        var invalidationCalls: [String] { lock.withLock { _invalidationCalls } }
        var reportedStates: [(envID: String, state: PrState, isDraft: Bool)] { lock.withLock { _reportedStates } }

        func setOriginIdentity(_ identity: PullRequestRoutingOriginIdentity?) { lock.withLock { _originIdentity = identity } }
        func setIdentity(_ identity: PullRequestRoutingAccountIdentity?, for envID: String) {
            lock.withLock { _identitiesByEnv[envID] = identity }
        }
        func setFailDetail(for envID: String, failing: Bool) {
            lock.withLock {
                if failing { _failDetailEnvs.insert(envID) } else { _failDetailEnvs.remove(envID) }
            }
        }
        func setFailAction(_ error: (any Error)?, for envID: String) {
            lock.withLock { _failActionByEnv[envID] = error }
        }
        func setHangDetail(_ gate: NonCooperativeGate?, for envID: String) {
            lock.withLock { _hangDetailGates[envID] = gate }
        }
        func setHangProbe(_ gate: NonCooperativeGate?, for envID: String) {
            lock.withLock { _hangProbeGates[envID] = gate }
        }
        func setHangReport(_ gate: NonCooperativeGate?) {
            lock.withLock { _hangReportGate = gate }
        }
        func waitForProbeStart() async {
            await withCheckedContinuation { cont in
                let started = lock.withLock { () -> Bool in
                    if _probeStarted { return true }
                    _probeStartedContinuation = cont
                    return false
                }
                if started { cont.resume() }
            }
        }
        func resetCalls() {
            lock.withLock {
                _detailCalls = []
                _detailExpectedAccounts = []
                _actionCalls = []
                _actionExpectedAccounts = []
                _guideCalls = []
                _invalidationCalls = []
                _reportedStates = []
                _probeStarted = false
                _probeStartedContinuation = nil
            }
        }

        private func baseTarget(strippingExpectedAccountFrom target: GoatPullRequestTarget) -> GoatPullRequestTarget {
            GoatPullRequestTarget(
                environmentId: target.environmentId,
                projectId: target.projectId,
                repository: target.repository,
                number: target.number,
                host: target.host,
                threadId: target.threadId,
                navigationUrl: target.navigationUrl,
                navigationId: target.navigationId
            )
        }

        private func verifySpyExpectedAccount(for target: GoatPullRequestTarget) throws {
            guard let expected = target.expectedAccountId else { return }
            let actual = lock.withLock { _identitiesByEnv[target.environmentId]?.accountId }
            if actual != expected {
                throw GoatCoreError.rpcFailure(message: "Spy routing account mismatch.")
            }
        }

        func loadPullRequestRoutingOrigin(target: GoatPullRequestTarget) async throws -> PullRequestRoutingOriginIdentity? {
            let (gate, startCont) = lock.withLock { () -> (NonCooperativeGate?, CheckedContinuation<Void, Never>?) in
                _probeStarted = true
                let cont = _probeStartedContinuation
                _probeStartedContinuation = nil
                return (_hangProbeGates[target.environmentId], cont)
            }
            startCont?.resume()
            if let gate { await gate.waitIgnoringCancellation() }
            return lock.withLock { _originIdentity }
        }

        func loadPullRequestRoutingIdentity(environmentID: String, host: String) async throws -> PullRequestRoutingAccountIdentity? {
            if let gate = lock.withLock({ _hangProbeGates[environmentID] }) {
                await gate.waitIgnoringCancellation()
            }
            return lock.withLock { _identitiesByEnv[environmentID] }
        }

        func reportPullRequestRoutedState(target: GoatPullRequestTarget, state: PrState, isDraft: Bool) async {
            let gate = lock.withLock { () -> NonCooperativeGate? in
                _reportedStates.append((target.environmentId, state, isDraft))
                return _hangReportGate
            }
            if let gate { await gate.waitIgnoringCancellation() }
        }

        func loadPullRequestDetailV2(target: GoatPullRequestTarget) async throws -> PullRequestDetailRecord {
            let (shouldFail, gate) = lock.withLock { () -> (Bool, NonCooperativeGate?) in
                _detailCalls.append(target.environmentId)
                _detailExpectedAccounts.append(target.expectedAccountId)
                return (_failDetailEnvs.contains(target.environmentId), _hangDetailGates[target.environmentId])
            }
            if let gate { await gate.waitIgnoringCancellation() }
            try verifySpyExpectedAccount(for: target)
            if shouldFail { throw GoatCoreError.environmentOffline(environmentID: target.environmentId) }
            let sample = try await base.loadPullRequestDetailV2(target: baseTarget(strippingExpectedAccountFrom: target))
            let entry = PullRequestListEntry(
                environmentId: target.environmentId,
                environmentLabel: target.environmentId,
                projectId: "dest-project-\(target.environmentId)",
                projectName: "Dest Project",
                repository: sample.entry.repository,
                number: sample.entry.number,
                host: target.host ?? sample.entry.host,
                title: sample.entry.title,
                url: sample.entry.url,
                state: sample.entry.state,
                isDraft: sample.entry.isDraft,
                headBranch: sample.entry.headBranch,
                baseBranch: sample.entry.baseBranch,
                headSha: sample.entry.headSha
            )
            return PullRequestDetailRecord(entry: entry, body: sample.body, checks: sample.checks, capabilities: sample.capabilities)
        }

        func runPullRequestAction(target: GoatPullRequestTarget, action: PullRequestMutationAction) async throws -> PullRequestDetailRecord {
            let errorToThrow = lock.withLock { () -> (any Error)? in
                _actionCalls.append(target.environmentId)
                _actionExpectedAccounts.append(target.expectedAccountId)
                return _failActionByEnv[target.environmentId]
            }
            try verifySpyExpectedAccount(for: target)
            if let errorToThrow { throw errorToThrow }
            return try await base.runPullRequestAction(target: baseTarget(strippingExpectedAccountFrom: target), action: action)
        }

        func loadPullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
            lock.withLock { _guideCalls.append(target.environmentId) }
            return try await base.loadPullRequestReviewGuide(target: target)
        }

        func invalidatePullRequests(environmentID: String, reference: PullRequestReference?) async throws {
            lock.withLock { _invalidationCalls.append(environmentID) }
        }

        private func unused() -> GoatCoreError { .coreBindingNotAttached(operation: "unused") }
        func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { try await base.loadWorkspaceSnapshot() }
        func selectMachine(id: String) async throws -> WorkspaceSnapshot { throw unused() }
        func reconnectMachine(id: String) async throws -> MachineSummary { throw unused() }
        func removeMachine(id: String) async throws -> WorkspaceSnapshot { throw unused() }
        func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { throw unused() }
        func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { throw unused() }
        func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { throw unused() }
        func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { throw unused() }
        func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { throw unused() }
        func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { throw unused() }
        func answerDecision(decisionID: String, answer: String) async throws { throw unused() }
        func snoozeInboxItem(itemID: String, durationLabel: String) async throws { throw unused() }
        func unsnoozeInboxItem(itemID: String, durationLabel: String) async throws { throw unused() }
        func markInboxItemRead(itemID: String) async throws { throw unused() }
        func markAllInboxRead() async throws { throw unused() }
        func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { throw unused() }
        func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { throw unused() }
        func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { throw unused() }
        func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { throw unused() }
        func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { throw unused() }
        func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { throw unused() }
        func cancelOutboxMessage(entryID: String) async throws { throw unused() }
        func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { throw unused() }
        func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { throw unused() }
        func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { throw unused() }
        func clearVolatileCache() async throws -> StorageCacheBreakdown { throw unused() }
        func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { throw unused() }
        func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { throw unused() }
        func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { throw unused() }
        func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { throw unused() }
        func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { throw unused() }
        func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { throw unused() }
        func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { throw unused() }
        func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { throw unused() }
        func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { throw unused() }
        func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { throw unused() }
        func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { throw unused() }
        func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { throw unused() }
        func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { throw unused() }
        func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { throw unused() }
        func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { throw unused() }
        func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { throw unused() }
        func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { throw unused() }
        func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { throw unused() }
        func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { throw unused() }
        func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { throw unused() }
    }

    func testDefaultOffPermissionKeepsAllRequestsOnOrigin() async throws {
        let box = MachineBox([Self.remoteMachine("remote-box"), Self.lanMachine("local-mac")])
        let store = DevicePullRequestRoutingStore(defaults: defaults) { box.list }
        _ = try await store.load()
        let spy = RoutingSpyClient()
        let router = PullRequestRoutingClient(underlying: spy, routingStore: store)

        _ = try await router.loadPullRequestDetailV2(target: Self.sampleTarget())
        _ = try await router.runPullRequestAction(target: Self.sampleTarget(), action: .reopen)

        XCTAssertEqual(spy.detailCalls, ["remote-box"])
        XCTAssertEqual(spy.actionCalls, ["remote-box"])
    }

    func testReadPermissionRoutesRemoteReadToLocalNormalizesProjectAndBlocksWrites() async throws {
        let box = MachineBox([Self.remoteMachine("remote-box"), Self.lanMachine("local-mac")])
        let store = DevicePullRequestRoutingStore(defaults: defaults) { box.list }
        _ = try await store.load()
        try await store.save(environmentID: "remote-box", permission: .read)
        try await store.save(environmentID: "local-mac", permission: .read)

        let spy = RoutingSpyClient()
        let router = PullRequestRoutingClient(underlying: spy, routingStore: store)

        let detail = try await router.loadPullRequestDetailV2(target: Self.sampleTarget())
        XCTAssertEqual(spy.detailCalls, ["local-mac"], "remote origin read routes to verified local destination")
        XCTAssertEqual(spy.detailExpectedAccounts, ["acct-42"], "routed read carries expectedAccountId")
        XCTAssertEqual(detail.entry.environmentId, "remote-box", "origin environmentId is preserved")
        XCTAssertEqual(detail.entry.projectId, "proj-goat", "origin projectId is preserved")
        XCTAssertEqual(detail.entry.projectName, "Origin Goat", "origin projectTitle is preserved")
        XCTAssertEqual(spy.reportedStates.count, 1)
        XCTAssertEqual(spy.reportedStates.first?.envID, "remote-box")

        // Writes require .readWrite on BOTH origin and destination, so .read keeps writes on origin.
        _ = try await router.runPullRequestAction(target: Self.sampleTarget(), action: .reopen)
        XCTAssertEqual(spy.actionCalls, ["remote-box"])
        XCTAssertTrue(spy.invalidationCalls.contains("local-mac"), "write invalidates prior routed reader")
    }

    func testReadWriteRoutesWriteInvalidatesReadersAndDoesNotRetryOfflineOrRpcFailure() async throws {
        let box = MachineBox([Self.remoteMachine("remote-box"), Self.lanMachine("local-mac")])
        let store = DevicePullRequestRoutingStore(defaults: defaults) { box.list }
        _ = try await store.load()
        try await store.save(environmentID: "remote-box", permission: .readWrite)
        try await store.save(environmentID: "local-mac", permission: .readWrite)

        let spy = RoutingSpyClient()
        let router = PullRequestRoutingClient(underlying: spy, routingStore: store)

        _ = try await router.runPullRequestAction(target: Self.sampleTarget(), action: .reopen)
        XCTAssertEqual(spy.actionCalls, ["local-mac"])
        XCTAssertEqual(spy.actionExpectedAccounts, ["acct-42"], "routed write carries expectedAccountId")
        XCTAssertTrue(spy.invalidationCalls.contains("remote-box"))
        XCTAssertTrue(spy.invalidationCalls.contains("local-mac"))

        // Post-dispatch failures (including environmentOffline on mid-RPC socket drop) must NOT retry on origin.
        for nonRetryable in [GoatCoreError.rpcFailure(message: "Merge blocked"), .environmentOffline(environmentID: "local-mac")] {
            spy.resetCalls()
            spy.setFailAction(nonRetryable, for: "local-mac")
            do {
                _ = try await router.runPullRequestAction(target: Self.sampleTarget(), action: .reopen)
                XCTFail("expected \(nonRetryable) to propagate without retrying on origin")
            } catch let err as GoatCoreError {
                XCTAssertEqual(err, nonRetryable)
            }
            XCTAssertEqual(spy.actionCalls, ["local-mac"])
        }

        // Provably pre-dispatch failures (.remoteOutdated) safely fall over to origin with expectedAccountId.
        spy.resetCalls()
        spy.setFailAction(GoatCoreError.remoteOutdated, for: "local-mac")
        _ = try await router.runPullRequestAction(target: Self.sampleTarget(), action: .reopen)
        XCTAssertEqual(spy.actionCalls, ["local-mac", "remote-box"])
        XCTAssertEqual(spy.actionExpectedAccounts, ["acct-42", "acct-42"])
    }

    func testTimeoutsBoundNonCooperativeProbesAndCandidateReads() async throws {
        let box = MachineBox([Self.remoteMachine("remote-box"), Self.lanMachine("local-mac")])
        let store = DevicePullRequestRoutingStore(defaults: defaults) { box.list }
        _ = try await store.load()
        try await store.save(environmentID: "remote-box", permission: .read)
        try await store.save(environmentID: "local-mac", permission: .read)

        let spy = RoutingSpyClient()
        let router = PullRequestRoutingClient(
            underlying: spy,
            routingStore: store,
            probeTimeoutNs: 50_000_000,
            readTimeoutNs: 50_000_000,
            reportTimeoutNs: 50_000_000
        )

        // Non-cooperative stuck candidate read (ignores Task cancellation) still times out and falls back to origin.
        let readGate = NonCooperativeGate()
        defer { readGate.release() }
        spy.setHangDetail(readGate, for: "local-mac")
        _ = try await router.loadPullRequestDetailV2(target: Self.sampleTarget())
        XCTAssertEqual(spy.detailCalls, ["local-mac", "remote-box"])

        // Non-cooperative stuck destination identity probe times out and skips candidate to origin.
        spy.resetCalls()
        spy.setHangDetail(nil, for: "local-mac")
        let probeGate = NonCooperativeGate()
        defer { probeGate.release() }
        spy.setHangProbe(probeGate, for: "local-mac")
        _ = try await router.loadPullRequestDetailV2(target: Self.sampleTarget())
        XCTAssertEqual(spy.detailCalls, ["remote-box"])

        // Non-cooperative stuck state report times out without hanging loadPullRequestDetailV2.
        spy.resetCalls()
        spy.setHangProbe(nil, for: "local-mac")
        let reportGate = NonCooperativeGate()
        defer { reportGate.release() }
        spy.setHangReport(reportGate)
        _ = try await router.loadPullRequestDetailV2(target: Self.sampleTarget())
        XCTAssertEqual(spy.detailCalls, ["local-mac"])
        XCTAssertEqual(spy.reportedStates.count, 1)
    }

    func testCancellationDuringVerificationNeverDispatchesWrite() async throws {
        let box = MachineBox([Self.remoteMachine("remote-box"), Self.lanMachine("local-mac")])
        let cancelGate = NonCooperativeGate()
        defer { cancelGate.release() }
        let enteredFinalCheck = NonCooperativeGate()
        let store = DevicePullRequestRoutingStore(defaults: defaults, loadedMachines: {
            if let trigger = box.armedSnapshotTrigger {
                box.armedSnapshotCount += 1
                if box.armedSnapshotCount == trigger {
                    enteredFinalCheck.release()
                    await cancelGate.waitIgnoringCancellation()
                }
            }
            return box.list
        })
        _ = try await store.load()
        try await store.save(environmentID: "remote-box", permission: .readWrite)
        try await store.save(environmentID: "local-mac", permission: .readWrite)

        let spy = RoutingSpyClient()
        let router = PullRequestRoutingClient(underlying: spy, routingStore: store)

        // 1. Cancel during origin identity probe -> propagates CancellationError, never falls back to dispatch.
        let probeGate = NonCooperativeGate()
        defer { probeGate.release() }
        spy.setHangProbe(probeGate, for: "remote-box")
        let probeCancelTask = Task { try await router.runPullRequestAction(target: Self.sampleTarget(), action: .reopen) }
        await spy.waitForProbeStart()
        probeCancelTask.cancel()
        do { _ = try await probeCancelTask.value; XCTFail("expected CancellationError during origin probe") } catch is CancellationError {}
        XCTAssertTrue(spy.actionCalls.isEmpty)

        // 2. Cancel during final post-probe isRoutingAllowed snapshot (3rd snapshot: plan=1, pre-probe=2, final=3).
        spy.setHangProbe(nil, for: "remote-box")
        box.armedSnapshotTrigger = 3
        let writeTask = Task { try await router.runPullRequestAction(target: Self.sampleTarget(), action: .reopen) }
        await enteredFinalCheck.waitIgnoringCancellation()
        writeTask.cancel()
        cancelGate.release()
        do { _ = try await writeTask.value; XCTFail("expected CancellationError during final isRoutingAllowed") } catch is CancellationError {}
        XCTAssertTrue(spy.actionCalls.isEmpty, "cancelled write must never dispatch after final verification")
    }

    func testPreviewClientRejectsMismatchedExpectedAccountIdAcrossReadsAndMutations() async {
        let preview = PreviewGoatCoreClient()
        let badTarget = GoatPullRequestTarget(
            environmentId: "mac-studio",
            projectId: "proj-goat",
            repository: "goat-si/goat",
            number: 6528,
            host: "github.com",
            expectedAccountId: "wrong-account"
        )
        do {
            _ = try await preview.loadPullRequestDetailV2(target: badTarget)
            XCTFail("expected detail account mismatch failure")
        } catch let error as GoatCoreError {
            XCTAssertEqual(error, .rpcFailure(message: "Pull request routing account mismatch."))
        } catch {
            XCTFail("unexpected error: \(error)")
        }

        do {
            try await preview.postPullRequestComment(target: badTarget, body: "should fail")
            XCTFail("expected comment account mismatch failure")
        } catch let error as GoatCoreError {
            XCTAssertEqual(error, .rpcFailure(message: "Pull request routing account mismatch."))
        } catch {
            XCTFail("unexpected error: \(error)")
        }

        do {
            try await preview.submitPullRequestReview(
                target: badTarget,
                submission: PRReviewSubmission(verdict: .comment, body: "should fail", comments: [], expectedHeadSHA: "4f1c2a9")
            )
            XCTFail("expected review account mismatch failure")
        } catch let error as GoatCoreError {
            XCTAssertEqual(error, .rpcFailure(message: "Pull request routing account mismatch."))
        } catch {
            XCTFail("unexpected error: \(error)")
        }
    }

    func testProductionWrappersStayFailClosedUntilLiveClientConforms() async {
        let protectedData = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
            backend: InMemoryKeychainBackend(),
            protectedDataGate: protectedData
        )
        let gate = BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedData))
        let unbackedCutover = CutoverGatedGoatCoreClient(underlying: UnconfiguredGoatCoreClient(), cutoverGate: gate)
        let previewCutover = CutoverGatedGoatCoreClient(underlying: PreviewGoatCoreClient(), cutoverGate: gate)

        // Before cutover completes, the gated wrapper itself answers false regardless of underlying client (#6766 rule).
        XCTAssertFalse(PullRequestRoutingSwitch.showsSection(for: unbackedCutover))
        XCTAssertFalse(PullRequestRoutingSwitch.showsSection(for: previewCutover))

        // After cutover completes, unbacked clients still stay false while a verifying client exposes routing.
        _ = await gate.awaitMigration(waitForUnlock: false)
        XCTAssertFalse(PullRequestRoutingSwitch.showsSection(for: unbackedCutover))
        XCTAssertTrue(PullRequestRoutingSwitch.showsSection(for: previewCutover))
    }

    func testAccountIdentityMismatchAndUnroutableEndpointsFailClosedToOrigin() async throws {
        let box = MachineBox([Self.remoteMachine("remote-box"), Self.lanMachine("local-mac")])
        let store = DevicePullRequestRoutingStore(defaults: defaults) { box.list }
        _ = try await store.load()
        try await store.save(environmentID: "remote-box", permission: .readWrite)
        try await store.save(environmentID: "local-mac", permission: .readWrite)

        let spy = RoutingSpyClient()
        spy.setIdentity(PullRequestRoutingAccountIdentity(provider: "github", host: "github.com", accountId: "different-user"), for: "local-mac")
        let router = PullRequestRoutingClient(underlying: spy, routingStore: store)

        _ = try await router.loadPullRequestDetailV2(target: Self.sampleTarget())
        XCTAssertEqual(spy.detailCalls, ["remote-box"], "mismatched account identity must fail closed to origin")

        // P19H-01: provider identity comparison must be exact (case-sensitive), matching RN `alternate.provider !== identity.provider`.
        spy.resetCalls()
        spy.setIdentity(PullRequestRoutingAccountIdentity(provider: "GitHub", host: "github.com", accountId: "acct-42"), for: "local-mac")
        _ = try await router.loadPullRequestDetailV2(target: Self.sampleTarget())
        XCTAssertEqual(spy.detailCalls, ["remote-box"], "provider differing only in case must fail closed to origin")

        // Even with matching identity, review guides and goat2-remote: threads are never routed.
        spy.resetCalls()
        spy.setIdentity(PullRequestRoutingAccountIdentity(provider: "github", host: "github.com", accountId: "acct-42"), for: "local-mac")
        _ = try await router.loadPullRequestReviewGuide(target: Self.sampleTarget())
        XCTAssertEqual(spy.guideCalls, ["remote-box"])

        _ = try await router.loadPullRequestDetailV2(target: Self.sampleTarget(threadId: "goat2-remote:thr-1"))
        XCTAssertEqual(spy.detailCalls, ["remote-box"])
    }

    func testRevocationImmediatelyStopsPullRequestRouting() async throws {
        let box = MachineBox([Self.remoteMachine("remote-box"), Self.lanMachine("local-mac")])
        let store = DevicePullRequestRoutingStore(defaults: defaults) { box.list }
        _ = try await store.load()
        try await store.save(environmentID: "remote-box", permission: .read)
        try await store.save(environmentID: "local-mac", permission: .read)

        let spy = RoutingSpyClient()
        let coordinator = PullRequestCoordinatorStore(
            client: spy,
            routingStore: store,
            preferences: PullRequestPreferencesStore(
                storage: MemoryPullRequestStorage(),
                settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
            )
        )
        let vm = PullRequestDetailViewModel(target: Self.sampleTarget(), coordinator: coordinator)

        _ = try await coordinator.client.loadPullRequestDetailV2(target: vm.target)
        XCTAssertEqual(spy.detailCalls, ["local-mac"])

        // Address change on destination immediately revokes trust and stops routing on the next read.
        spy.resetCalls()
        box.list[1] = Self.lanMachine("local-mac", address: "192.168.1.99:47021")
        _ = try await coordinator.client.loadPullRequestDetailV2(target: vm.target)
        XCTAssertEqual(spy.detailCalls, ["remote-box"], "changed address revokes trust before PR dispatch")
    }

    func testPullRequestsDestinationsWiresDeviceRoutingStore() async throws {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { _ in })
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        await workspace.refresh()
        PullRequestsDestinations.register(
            into: navigator.registry,
            workspace: workspace,
            preferences: PullRequestPreferencesStore(
                storage: MemoryPullRequestStorage(),
                settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
            ),
            routingDefaults: defaults
        )
        XCTAssertTrue(navigator.canOpen(.pullRequests))
        XCTAssertTrue(navigator.canOpen(.pullRequest))
    }
}
