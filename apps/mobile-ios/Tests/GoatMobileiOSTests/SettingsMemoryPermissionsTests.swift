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
