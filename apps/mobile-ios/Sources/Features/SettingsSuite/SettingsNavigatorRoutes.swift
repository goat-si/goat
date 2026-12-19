import Foundation

/// Settings route requests and navigator routes are the same RN routes (Stack.tsx); these convert between them so
/// the app navigator can open this lane's pages and hand the request back to the page builder.
extension GoatRoute {
    public init?(settings request: SettingsRouteRequest) {
        guard let name = GoatRouteName(rawValue: request.name.rawValue) else { return nil }
        switch name {
        case .settingsEnvironmentDetail:
            guard let id = request.params["environmentId"] else { return nil }
            self = .settingsEnvironmentDetail(environmentId: id)
        case .settingsOpenSourceLicense:
            guard let key = request.params["entryKey"] else { return nil }
            self = .settingsOpenSourceLicense(entryKey: key)
        case .settingsLegal:
            self = .settingsLegal
        default:
            guard let route = GoatRoute.settingsPageRoute(name, GoatRouteParams(request.params)) else { return nil }
            self = route
        }
    }
}

extension SettingsRouteRequest {
    public init?(route: GoatRoute) {
        guard let name = SettingsRouteName(rawValue: route.name.rawValue) else { return nil }
        switch route {
        case .settingsEnvironmentDetail(let id):
            self.init(name, params: ["environmentId": id])
        case .settingsOpenSourceLicense(let key):
            self.init(name, params: ["entryKey": key])
        case .settingsPage(_, let params):
            self.init(name, params: params.values)
        default:
            self.init(name)
        }
    }
}
