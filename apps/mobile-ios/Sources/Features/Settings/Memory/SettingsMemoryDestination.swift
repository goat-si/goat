import Foundation

/// Mirrors SettingsMemoryRouteScreen.logic.ts:25-46 for the route parameters carried by native navigation.
public enum SettingsMemoryDestination {
    public static func isValid(_ params: [String: String]) -> Bool {
        let environment = params["environmentId"]
        let space = params["memorySpaceId"]
        let memory = params["memoryId"]
        let resolution = params["resolutionId"]
        let project = params["projectKey"]
        let projectEnvironment = params["projectEnvironmentId"]
        let thread = params["threadId"]
        let threadEnvironment = params["threadEnvironmentId"]
        if let environment, environment.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return false }
        for value in [space, memory, resolution].compactMap({ $0 }) {
            guard GoatCoreMemoryWireValidation.isMemoryID(value) else { return false }
        }
        guard environment != nil || (space == nil && memory == nil && resolution == nil),
              space != nil || memory == nil,
              memory != nil || resolution == nil,
              (project == nil) == (projectEnvironment == nil),
              (thread == nil) == (threadEnvironment == nil),
              projectEnvironment == nil || projectEnvironment == environment,
              threadEnvironment == nil || threadEnvironment == environment else { return false }
        return true
    }
}
