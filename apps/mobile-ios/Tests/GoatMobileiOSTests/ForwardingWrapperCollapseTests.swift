import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("MIG-01 Forwarding Wrapper Collapse")
struct ForwardingWrapperCollapseTests {
    private func makeGate(unlocked: Bool) -> BootstrapCutoverGate {
        let protectedData = ProtectedDataGate(provider: FakeProtectedDataProvider(available: unlocked))
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: GoatAppIdentity.dev.keychainAccessGroup,
            backend: InMemoryKeychainBackend(),
            protectedDataGate: protectedData
        )
        return BootstrapCutoverGate(
            migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedData)
        )
    }

    @Test func existentialDispatchForwardsEveryCollapsedDomainThroughCutoverGate() async throws {
        let gate = makeGate(unlocked: true)
        _ = await gate.awaitMigration(waitForUnlock: false)
        let preview = PreviewGoatCoreClient()
        let gated: any GoatCoreClientProtocol = CutoverGatedGoatCoreClient(underlying: preview, cutoverGate: gate)

        // Sync capabilities on existential `any GoatCoreClientProtocol`
        #expect(gated.canLoadWorkspaceMedia == preview.canLoadWorkspaceMedia)
        #expect(gated.canLoadMemory == preview.canLoadMemory)
        #expect(gated.canLoadProviderAccounts == preview.canLoadProviderAccounts)
        #expect(gated.canLoadProjectOverview == preview.canLoadProjectOverview)
        #expect(gated.servesPendingNewThreadCreations == preview.servesPendingNewThreadCreations)
        #expect(gated.projectsManagerClient != nil)

        // Core + extension-defaulted protocol requirements must dispatch via `GoatCoreClientForwarding`
        // rather than falling back to `GoatCoreClientProtocol` fail-closed defaults.
        let workspace = try await gated.loadWorkspaceSnapshot()
        #expect(!workspace.machines.isEmpty)
        let envID = try #require(workspace.machines.first?.id)
        let threadID = try #require(workspace.threads.first?.id)

        _ = try await gated.loadThreadChrome(threadID: threadID)
        _ = try await gated.loadNewTaskContext()
        _ = try await gated.loadBotSettingsHome()
        _ = try await gated.loadProjectOverviewSnapshot()
        _ = try await gated.loadScheduledTasks(environmentID: envID)
        _ = try await gated.loadHostNotificationSettings(environmentID: envID)
        _ = try await gated.loadThreadServerSettings(environmentID: envID)
        _ = try await gated.loadHostMemorySnapshot(environmentID: envID)
        _ = try await gated.loadProviderAccounts(environmentID: envID)
        _ = try await gated.fetchMediaCapabilities(environmentId: envID)
        _ = try await gated.loadPullRequestList(request: .init(environmentId: envID, controls: .init()))

        // Artifacts & PullRequestRoutingVerifying conformances through `GoatCoreClientForwarding`
        let artifactsClient = try #require(gated as? any GoatArtifactsClientProtocol)
        _ = try await artifactsClient.listArtifacts(machineID: envID)

        let routingClient = try #require(gated as? any PullRequestRoutingVerifying)
        #expect(routingClient.supportsPullRequestRoutingVerification == preview.supportsPullRequestRoutingVerification)
    }

    @Test func lockedCutoverGateBlocksStreamsAndSyncCapabilities() async {
        let gate = makeGate(unlocked: false)
        let preview = PreviewGoatCoreClient()
        let gated = CutoverGatedGoatCoreClient(underlying: preview, cutoverGate: gate)

        #expect(!gated.canLoadWorkspaceMedia)
        #expect(!gated.canLoadMemory)
        #expect(!gated.canLoadProviderAccounts)
        #expect(!gated.canLoadProjectOverview)
        #expect(!gated.servesPendingNewThreadCreations)
        #expect(!gated.supportsPullRequestRoutingVerification)
        #expect(gated.projectsManagerClient == nil)
        #expect(gated.fleetTarget(environmentId: "env-1") == nil)

        // AsyncThrowingStream forwarders must fail closed before touching underlying
        var agentsThrewCutover = false
        do {
            for try await _ in gated.subscribeThreadAgents(environmentID: "env-1", threadID: "t-1") {}
        } catch GoatCoreError.rpcFailure(let message) {
            agentsThrewCutover = message.contains("Unlock your iPhone")
        } catch {}
        #expect(agentsThrewCutover)

        var bgThrewCutover = false
        do {
            for try await _ in gated.subscribeThreadBackgroundWork(environmentID: "env-1", threadID: "t-1") {}
        } catch GoatCoreError.rpcFailure(let message) {
            bgThrewCutover = message.contains("Unlock your iPhone")
        } catch {}
        #expect(bgThrewCutover)
    }

    private final class AtomicCount: @unchecked Sendable {
        private let lock = NSLock()
        private var count = 0
        var value: Int { lock.withLock { count } }
        func increment() { lock.withLock { count += 1 } }
    }

    @Test func deferredClientKeepsLazyInitOnSyncGettersAndRoutedStateReport() async throws {
        let cacheDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-mig01-deferred-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: cacheDir) }

        let bridgeCreations = AtomicCount()
        let protectedData = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let bootstrap = GoatAppBootstrap(
            identity: .dev,
            protectedDataGate: protectedData,
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: InMemoryKeychainBackend(),
            cacheDirectoryOverride: cacheDir,
            bridgeFactory: { _, _, _ in
                bridgeCreations.increment()
                return FakeNativeClientBridge()
            }
        )
        _ = await bootstrap.awaitCutoverMigration(waitForUnlock: false)

        let gated = try #require(bootstrap.coreClient as? CutoverGatedGoatCoreClient)
        let deferred = try #require(gated.underlying as? DeferredLiveGoatCoreClient)

        // Sync capability getters & reportPullRequestRoutedState must NEVER eagerly boot LiveGoatCoreClient
        #expect(deferred.resolvedClientIfReady() == nil)
        #expect(!deferred.canLoadMemory)
        #expect(!deferred.canLoadProviderAccounts)
        #expect(!deferred.canLoadProjectOverview)
        #expect(!deferred.canLoadWorkspaceMedia)
        #expect(!deferred.servesPendingNewThreadCreations)
        #expect(!deferred.supportsPullRequestRoutingVerification)
        #expect(deferred.projectsManagerClient == nil)
        #expect(deferred.supportsHistorySearch)
        await deferred.reportPullRequestRoutedState(
            target: .init(environmentId: "env-1", projectId: "p-1", repository: "o/r", number: 1),
            state: .open,
            isDraft: false
        )
        #expect(bridgeCreations.value == 0)

        // First async call through existential `any GoatCoreClientProtocol` resolves lazily once
        let existential: any GoatCoreClientProtocol = gated
        _ = try await existential.loadWorkspaceSnapshot()
        #expect(bridgeCreations.value == 1)
        #expect(deferred.resolvedClientIfReady() != nil)
    }

    @Test func unconfiguredClientPreservesExactCoreBindingNotAttachedErrors() async {
        let client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient()

        await #expect(throws: GoatCoreError.coreBindingNotAttached(operation: "loadWorkspaceSnapshot")) {
            _ = try await client.loadWorkspaceSnapshot()
        }
        await #expect(throws: GoatCoreError.coreBindingNotAttached(operation: "dispatchMessage(t-1)")) {
            _ = try await client.dispatchMessage(
                threadID: "t-1",
                text: "hi",
                attachments: [],
                configuration: nil,
                dispatchMode: .auto
            )
        }
        await #expect(throws: GoatCoreError.coreBindingNotAttached(operation: "resumeThread(t-1)")) {
            _ = try await client.resumeThread(threadID: "t-1")
        }
        await #expect(throws: GoatCoreError.coreBindingNotAttached(operation: "startSideChat(t-1)")) {
            _ = try await client.startSideChat(threadID: "t-1", prompt: "hi")
        }
        await #expect(throws: GoatCoreError.coreBindingNotAttached(operation: "performPullRequestAction(pr-9)")) {
            _ = try await client.performPullRequestAction(prID: "pr-9", action: .approve(expectedHeadSHA: "abc"))
        }
    }
}
