import Foundation

/// Mirrors SettingsMemoryRouteScreen.logic.ts:25-46 for the route parameters carried by native navigation.
public enum SettingsMemoryDestination {
    public static func isValid(_ params: [String: String]) -> Bool {
        let environment = params["environmentId"]
        let space = params["memorySpaceId"]
        let memory = params["memoryId"]
        let resolution = params["resolutionId"]
        if let environment, environment.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return false }
        for value in [space, memory, resolution].compactMap({ $0 }) {
            guard UUID(uuidString: value) != nil else { return false }
        }
        guard environment != nil || (space == nil && memory == nil && resolution == nil),
              space != nil || memory == nil,
              memory != nil || resolution == nil else { return false }
        return true
    }
}
