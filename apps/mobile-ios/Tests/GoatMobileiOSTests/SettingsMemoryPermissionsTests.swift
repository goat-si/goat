import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory permissions")
struct SettingsMemoryPermissionsTests {
    @Test func malformedNullGrantFieldsCannotEnableLegacyFallback() {
        let permissionsNull = #"{"authenticated":true,"scopes":["orchestration:operate"],"permissions":null,"proxiedByHub":false,"isGoat2Pen":false}"#
        let markerNull = #"{"authenticated":true,"scopes":["orchestration:operate"],"serverUpdateScope":null,"proxiedByHub":false,"isGoat2Pen":false}"#
        let transportMissing = #"{"authenticated":true,"permissions":["settings:write"]}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryAccessSnapshot.self, from: Data(permissionsNull.utf8)) }
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryAccessSnapshot.self, from: Data(markerNull.utf8)) }
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryAccessSnapshot.self, from: Data(transportMissing.utf8)) }
    }
    @Test func explicitPermissionsOverrideLegacyScopesAndAuthenticationIsRequired() {
        let scopes = ["memory:read", "orchestration:read", "orchestration:operate"]
        #expect(!SettingsMemoryPermissions(authenticated: false, scopes: scopes, proxiedByHub: false, isGoat2Pen: false).canReadSource)
        let explicitEmpty = SettingsMemoryPermissions(authenticated: true, scopes: scopes, permissions: [], proxiedByHub: false, isGoat2Pen: false)
        #expect(!explicitEmpty.canRead && !explicitEmpty.canReadSource && !explicitEmpty.canAdminister)
        let explicitLegacy = SettingsMemoryPermissions(authenticated: true, scopes: scopes, permissions: ["orchestration:operate"], proxiedByHub: false, isGoat2Pen: false)
        #expect(!explicitLegacy.canAdminister)
        let direct = SettingsMemoryPermissions(authenticated: true, scopes: [], permissions: ["memory:read", "orchestration:read"], proxiedByHub: false, isGoat2Pen: false)
        #expect(direct.canReadSource && !direct.canWrite)
    }

    @Test func legacyParentsApplyOnlyWithoutModernScopeMarker() {
        let scopes = ["orchestration:read", "orchestration:operate", "memory:write"]
        let legacy = SettingsMemoryPermissions(authenticated: true, scopes: scopes, proxiedByHub: false, isGoat2Pen: false)
        #expect(legacy.canAdminister && legacy.canImport && !legacy.canCompareImports)
        let modern = SettingsMemoryPermissions(authenticated: true, scopes: scopes, serverUpdateScope: "settings:write", proxiedByHub: false, isGoat2Pen: false)
        #expect(!modern.canAdminister && !modern.canImport)
    }

    @Test func sourceAndImportNeedEveryRequiredScope() {
        let readOnly = SettingsMemoryPermissions(authenticated: true, permissions: ["memory:read"], proxiedByHub: false, isGoat2Pen: false)
        #expect(readOnly.canRead && !readOnly.canReadSource && !readOnly.canImport)
        let importer = SettingsMemoryPermissions(authenticated: true, permissions: ["memory:write", "filesystem:read"], proxiedByHub: false, isGoat2Pen: false)
        #expect(importer.canImport && !importer.canCompareImports)
        let comparator = SettingsMemoryPermissions(authenticated: true, permissions: ["memory:read", "memory:write", "filesystem:read"], proxiedByHub: false, isGoat2Pen: false)
        #expect(comparator.canCompareImports)
    }

    @Test func hubProxyAndGoat2PhoneRestrictionsAreRespected() {
        let all = ["memory:read", "memory:write", "orchestration:read", "filesystem:read", "settings:write"]
        let proxied = SettingsMemoryPermissions(authenticated: true, permissions: all, proxiedByHub: true, isGoat2Pen: false)
        #expect(!proxied.canRead && !proxied.canWrite && !proxied.canReadSource && !proxied.canAdminister)
        let goat2 = SettingsMemoryPermissions(authenticated: true, permissions: all, proxiedByHub: false, isGoat2Pen: true)
        #expect(goat2.canRead && goat2.canWrite && goat2.canReadSource)
        #expect(!goat2.canAdminister && !goat2.canImport && !goat2.canRevert && !goat2.canMutateSuggestions)
    }
}

@Suite("Settings Memory Preview access feed")
struct SettingsMemoryPreviewAccessTests {
    @Test func transportDenialsDoNotPretendToBeMissingUserGrants() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let id = "00000000-0000-4000-8000-000000000002"
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, permissions: ["memory:read", "memory:write"], proxiedByHub: true, isGoat2Pen: false))
        do {
            _ = try await client.readLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space, memoryId: id))
            Issue.record("Expected hub proxy denial")
        } catch let error as GoatCoreLegacyMemoryAuthorizationError {
            #expect(error.requiredPermission == "hub:proxy")
        }
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, permissions: ["memory:read", "memory:write"], proxiedByHub: false, isGoat2Pen: true))
        let revert = GoatCoreLegacyMemoryRevertInput(memorySpaceId: space, operationId: "00000000-0000-4000-8000-000000000010",
            memoryId: id, resolutionId: "00000000-0000-4000-8000-000000000006", restoredRevisionId: "00000000-0000-4000-8000-000000000003",
            expectedHeads: ["00000000-0000-4000-8000-000000000004"])
        do {
            _ = try await client.revertLegacyMemoryResolution(environmentID: environment, input: revert)
            Issue.record("Expected phone frame denial")
        } catch let error as GoatCoreLegacyMemoryAuthorizationError {
            #expect(error.requiredPermission == "memory:write")
            #expect(error.message == "This action is only available on the host desktop app.")
        }
    }

    @Test func deniedOperationsReportTheRequiredPermission() async throws {
        let client = PreviewGoatCoreClient(legacyMemoryFixture: .threadEvidence)
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let id = "00000000-0000-4000-8000-000000000002"
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, permissions: ["memory:read"], proxiedByHub: false, isGoat2Pen: false))
        do {
            _ = try await client.forgetLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
                operationId: "00000000-0000-4000-8000-000000000010", memoryId: id,
                expectedHeads: ["00000000-0000-4000-8000-000000000004"]))
            Issue.record("Expected authorization failure")
        } catch let error as GoatCoreLegacyMemoryAuthorizationError {
            #expect(error.requiredPermission == "memory:write" && error.requiredScope == "memory:write")
        }
        let source = GoatCoreLegacyMemoryReadSourceInput(memorySpaceId: space, memoryId: id, limit: 20,
            sourceThread: .init(environmentId: environment, threadId: "synthetic-source-thread"), messageIds: ["synthetic-message"])
        do {
            _ = try await client.readLegacyMemorySource(environmentID: environment, input: source)
            Issue.record("Expected authorization failure")
        } catch let error as GoatCoreLegacyMemoryAuthorizationError {
            #expect(error.requiredPermission == "orchestration:read" && error.requiredScope == "orchestration:read")
        }
    }

    @Test func revocationClosesExistingLegacyChangeStream() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let stream = try await client.subscribeLegacyMemoryChanges(environmentID: environment,
            memorySpaceID: "00000000-0000-4000-8000-000000000001")
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, permissions: [], proxiedByHub: false, isGoat2Pen: false))
        let closed = try await withThrowingTaskGroup(of: Bool.self) { group in
            group.addTask { var iterator = stream.makeAsyncIterator(); return try await iterator.next() == nil }
            // discipline-allow: test-fixed-sleep Bounds an in-process stream wait; no child process is started.
            group.addTask { try await Task.sleep(for: .seconds(15)); return false }
            let value = try await group.next() ?? false
            group.cancelAll()
            return value
        }
        #expect(closed)
    }

    @Test func readOnlyAndProxiedPreviewSessionsCannotMutateOrRead() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let id = "00000000-0000-4000-8000-000000000002"
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, permissions: ["memory:read"], proxiedByHub: false, isGoat2Pen: false))
        let forget = GoatCoreLegacyMemoryForgetInput(memorySpaceId: space, operationId: "00000000-0000-4000-8000-000000000010",
            memoryId: id, expectedHeads: ["00000000-0000-4000-8000-000000000004"])
        do {
            _ = try await client.forgetLegacyMemory(environmentID: environment, input: forget)
            Issue.record("A read-only Preview session must not forget memory")
        } catch { }
        let retained = try await client.readLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space, memoryId: id))
        #expect(retained.status == "active")
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, permissions: ["memory:read", "memory:write"], proxiedByHub: true, isGoat2Pen: false))
        do {
            _ = try await client.readLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space, memoryId: id))
            Issue.record("A hub-proxied legacy Memory read must fail")
        } catch { }
    }

    @Test func revokedPreviewGrantsDenyReadsAndSourceAccess() async throws {
        let client = PreviewGoatCoreClient(legacyMemoryFixture: .threadEvidence)
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let id = "00000000-0000-4000-8000-000000000002"
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, permissions: [], proxiedByHub: false, isGoat2Pen: false))
        do {
            _ = try await client.readLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space, memoryId: id))
            Issue.record("A revoked Preview read must fail")
        } catch { }
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, permissions: ["memory:read"], proxiedByHub: false, isGoat2Pen: false))
        let source = GoatCoreLegacyMemoryReadSourceInput(memorySpaceId: space, memoryId: id, limit: 20,
            sourceThread: .init(environmentId: environment, threadId: "synthetic-source-thread"), messageIds: ["synthetic-message"])
        do {
            _ = try await client.readLegacyMemorySource(environmentID: environment, input: source)
            Issue.record("Source access also requires orchestration:read")
        } catch { }
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, permissions: ["memory:read", "orchestration:read"], proxiedByHub: false, isGoat2Pen: false))
        let result = try await client.readLegacyMemorySource(environmentID: environment, input: source)
        #expect(result.messages.count == 1)
    }

    @Test func explicitRevocationIsPublished() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let stream = try await client.subscribeLegacyMemoryAccess(environmentID: environment)
        var iterator = stream.makeAsyncIterator()
        let initial = try #require(try await iterator.next())
        #expect(SettingsMemoryPermissions(snapshot: initial).canReadSource)
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, scopes: ["memory:read", "orchestration:read"], permissions: [], serverUpdateScope: nil,
                proxiedByHub: false, isGoat2Pen: false))
        let revoked = try #require(try await iterator.next())
        #expect(!SettingsMemoryPermissions(snapshot: revoked).canReadSource)
    }
}
