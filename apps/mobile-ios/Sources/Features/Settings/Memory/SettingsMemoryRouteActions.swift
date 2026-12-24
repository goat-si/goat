import Foundation

// SettingsMemoryRouteScreen.tsx:198-220,475-505.
public struct SettingsMemoryRouteAction: Identifiable, Equatable, Sendable {
    public let title: String
    public let request: SettingsRouteRequest
    public var id: SettingsRouteName { request.name }
}
@MainActor public enum SettingsMemoryRouteActions {
    public static func openMemory(environmentID: String) -> SettingsRouteRequest {
        SettingsRouteRequest(.settingsMemory, params: ["environmentId": environmentID])
    }
    public static func offline(environmentID: String?, canOpen: (SettingsRouteName) -> Bool) -> [SettingsMemoryRouteAction] {
        var result: [SettingsMemoryRouteAction] = []
        if let environmentID, canOpen(.settingsEnvironmentDetail) {
            result.append(.init(title: GoatL10n.sourceText("Open environment connection"), request: .init(.settingsEnvironmentDetail, params: ["environmentId": environmentID])))
        }
        if canOpen(.settingsEnvironments) {
            result.append(.init(title: GoatL10n.sourceText("Saved environments"), request: .init(.settingsEnvironments)))
        }
        return result
    }
}
