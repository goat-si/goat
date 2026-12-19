import Testing
@testable import GoatMobileiOSCore

// RN SettingsMemoryRouteScreen.logic.ts:25-46 rejects incomplete links.
@Suite("Settings Memory destination")
struct SettingsMemoryDestinationTests {
    @Test func acceptsChooserAndEnvironment() {
        #expect(SettingsMemoryDestination.isValid([:]))
        #expect(SettingsMemoryDestination.isValid(["environmentId": "machine-a"]))
    }

    @Test func rejectsDependentParametersWithoutTheirParents() {
        #expect(!SettingsMemoryDestination.isValid(["memorySpaceId": "8bcfa7f9-73e7-4e56-81e0-cae321181234"]))
        #expect(!SettingsMemoryDestination.isValid(["environmentId": "machine-a", "memoryId": "8bcfa7f9-73e7-4e56-81e0-cae321181235"]))
        #expect(!SettingsMemoryDestination.isValid(["environmentId": "machine-a", "resolutionId": "8bcfa7f9-73e7-4e56-81e0-cae321181236"]))
        #expect(SettingsMemoryDestination.isValid([
            "environmentId": "machine-a", "memorySpaceId": "8bcfa7f9-73e7-4e56-81e0-cae321181234", "memoryId": "8bcfa7f9-73e7-4e56-81e0-cae321181235",
            "resolutionId": "8bcfa7f9-73e7-4e56-81e0-cae321181236"
        ]))
    }

    @Test func scopedReferencesMustBelongToTheSelectedEnvironment() {
        #expect(SettingsMemoryDestination.isValid(["environmentId": "machine-a", "projectKey": "project", "projectEnvironmentId": "machine-a", "threadId": "thread", "threadEnvironmentId": "machine-a"]))
        #expect(!SettingsMemoryDestination.isValid(["environmentId": "machine-a", "projectKey": "project", "projectEnvironmentId": "machine-b"]))
        #expect(!SettingsMemoryDestination.isValid(["environmentId": "machine-a", "threadId": "thread", "threadEnvironmentId": "machine-b"]))
        #expect(!SettingsMemoryDestination.isValid(["projectKey": "project", "projectEnvironmentId": "machine-a"]))
        #expect(!SettingsMemoryDestination.isValid(["environmentId": "machine-a", "projectKey": "project"]))
        #expect(!SettingsMemoryDestination.isValid(["environmentId": "machine-a", "threadEnvironmentId": "machine-a"]))
    }
}
