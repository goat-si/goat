import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy hub sharing")
struct SettingsMemoryLegacyHubTests {
    private let hub = "synthetic-selected-tunnel"
    private let device = "synthetic-device"
    private let space = "00000000-0000-4000-8000-000000000001"
    @Test func provisionInstallAndAcknowledgeUseVersionFences() async throws {
        let client = PreviewGoatCoreClient()
        let initial = try await client.loadLegacyMemoryHubSettings(environmentID: hub)
        #expect(initial.settings == .hub(memorySpaceId: space) && initial.version == 1 && initial.members.isEmpty)
        let provision = GoatCoreLegacyMemoryHubUpdateInput(requestId: "00000000-0000-4000-8000-000000000071", expectedVersion: initial.version,
            action: .provisionMember(environmentId: device))
        let provisioned = try await client.updateLegacyMemoryHubSettings(environmentID: hub, input: provision)
        let credential = try #require(provisioned.credential)
        #expect(provisioned.view.version == 2 && provisioned.view.members.first?.status == .pendingAck)
        #expect(!String(reflecting: credential).contains(credential.credential))
        #expect(try await client.updateLegacyMemoryHubSettings(environmentID: hub, input: provision) == provisioned)
        let target = try await client.loadLegacyMemoryHubSettings(environmentID: device)
        let install = GoatCoreLegacyMemoryHubUpdateInput(requestId: "00000000-0000-4000-8000-000000000072", expectedVersion: target.version,
            action: .installCredential(hubEnvironmentId: hub, endpoint: "https://hub.example.test", memorySpaceId: space, credential: credential.credential))
        let installed = try await client.updateLegacyMemoryHubSettings(environmentID: device, input: install)
        #expect(installed.credential == nil)
        let acknowledge = GoatCoreLegacyMemoryHubUpdateInput(requestId: "00000000-0000-4000-8000-000000000073", expectedVersion: provisioned.view.version,
            action: .acknowledgeCredential(credentialRequestId: provision.requestId))
        let acknowledged = try await client.updateLegacyMemoryHubSettings(environmentID: hub, input: acknowledge)
        #expect(acknowledged.view.members.first?.status == .active)
        #expect(acknowledged.credential == nil)
        let replayAfterAck = try await client.updateLegacyMemoryHubSettings(environmentID: hub, input: provision)
        #expect(replayAfterAck.credential == nil)
        #expect(replayAfterAck.view.members.first?.status == .active)
    }
    @Test func sharingRequiresSettingsWriteAndRejectsStaleUpdates() async throws {
        let client = PreviewGoatCoreClient()
        let stale = GoatCoreLegacyMemoryHubUpdateInput(requestId: "00000000-0000-4000-8000-000000000074", expectedVersion: 0,
            action: .configure(.disabled))
        do {
            _ = try await client.updateLegacyMemoryHubSettings(environmentID: hub, input: stale)
            Issue.record("Stale sharing update must fail")
        } catch let error as GoatCoreLegacyMemoryError { #expect(error.code == .revisionChanged) }
        try client.setPreviewLegacyMemoryAccess(environmentID: device,
            snapshot: .init(authenticated: true, permissions: ["memory:read"], proxiedByHub: false, isGoat2Pen: false))
        do {
            _ = try await client.loadLegacyMemoryHubSettings(environmentID: device)
            Issue.record("Sharing settings must require settings:write")
        } catch let error as GoatCoreLegacyMemoryAuthorizationError { #expect(error.requiredPermission == "settings:write") }
        let hubAfterDeviceRevocation = try await client.loadLegacyMemoryHubSettings(environmentID: hub)
        #expect(hubAfterDeviceRevocation.version == 1)
    }
    @Test func supersededCredentialCannotBeReplayed() async throws {
        let client = PreviewGoatCoreClient()
        let first = GoatCoreLegacyMemoryHubUpdateInput(requestId: "00000000-0000-4000-8000-000000000075", expectedVersion: 1,
            action: .provisionMember(environmentId: device))
        let provisioned = try await client.updateLegacyMemoryHubSettings(environmentID: hub, input: first)
        let rotate = GoatCoreLegacyMemoryHubUpdateInput(requestId: "00000000-0000-4000-8000-000000000076", expectedVersion: provisioned.view.version,
            action: .rotateMemberCredential(environmentId: device))
        _ = try await client.updateLegacyMemoryHubSettings(environmentID: hub, input: rotate)
        do {
            _ = try await client.updateLegacyMemoryHubSettings(environmentID: hub, input: first)
            Issue.record("A superseded credential must not be replayed")
        } catch let error as GoatCoreLegacyMemoryError { #expect(error.code == .identityMismatch) }
    }

    @Test func disablingSharingRetainsReadableLocalMemory() async throws {
        let client = PreviewGoatCoreClient()
        let disable = GoatCoreLegacyMemoryHubUpdateInput(requestId: "00000000-0000-4000-8000-000000000077", expectedVersion: 1,
            action: .configure(.disabled))
        _ = try await client.updateLegacyMemoryHubSettings(environmentID: hub, input: disable)
        let status = try await client.loadLegacyMemorySyncStatus(environmentID: hub, input: .init(includeRetainedLocalSpaceId: true))
        #expect(status.state == "disabled" && status.memorySpaceId == nil)
        #expect(status.retainedLocalSpaceIdPresent && status.retainedLocalSpaceId == space)
        let saved = try await client.readLegacyMemory(environmentID: hub, input: .init(memorySpaceId: space,
            memoryId: "00000000-0000-4000-8000-000000000002"))
        #expect(saved.payload?.text == "Synthetic memory body")
    }

    @Test func wellFormedCredentialCanBeInstalledBeforeRemoteConnection() async throws {
        let client = PreviewGoatCoreClient()
        let install = GoatCoreLegacyMemoryHubUpdateInput(requestId: "00000000-0000-4000-8000-000000000078", expectedVersion: 1,
            action: .installCredential(hubEnvironmentId: "synthetic-other-hub", endpoint: "https://hub.example.test",
                memorySpaceId: space, credential: String(repeating: "z", count: 43)))
        let result = try await client.updateLegacyMemoryHubSettings(environmentID: device, input: install)
        guard case .member(let hubID, let endpoint, _, let installedSpace) = result.view.settings else {
            Issue.record("Expected member settings"); return
        }
        #expect(hubID == "synthetic-other-hub" && endpoint == "https://hub.example.test" && installedSpace == space)
        #expect(result.credential == nil)
    }

}
