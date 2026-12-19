import SwiftUI

/// The one place feature lanes register the native screen for an RN route (charter section 4: one line per
/// route is the hook a lane adds outside its own files). Runs after `WorkspaceViewModel`'s own
/// registrations, so a line here replaces them. Example:
///
/// ```swift
/// registry.register(.settingsUsage) { _ in UsageScreenView(client: workspace.client) }
/// registry.register(.gitOverview) { route in
///     if case .gitOverview(let ref) = route { GitOverviewSheet(thread: ref, client: workspace.client) }
/// }
/// ```
///
/// Routes with no line here and no workspace registration are refused by `GoatNavigator` (assertion in
/// Debug), and entry points that RN only shows for working screens stay hidden.
@MainActor
public enum GoatAppDestinations {
    public static func register(into registry: GoatDestinationRegistry, workspace: WorkspaceViewModel) {
        // One app-wide preference document, created once with the registrations (RN keeps one settings store).
        let settingsPreferences = SettingsPreferences(storage: UserDefaultsPreferenceStorage())
        registry.register(.settings) { [weak workspace] _ in
            // Drawn only while the Settings tab is open: the shell keeps hidden slots mounted inside its one
            // NavigationStack, so a hidden hub would still put its "Settings" title, toolbar and rows into the
            // shared navigation bar and the accessibility tree on every tab. Closing removes the hub, which resets
            // its scope and checklist review the way settingsClosed() does.
            if let workspace, workspace.navigator.isSettingsOpen {
                SettingsTabRootView(
                    client: workspace.client,
                    preferences: settingsPreferences,
                    isOpen: workspace.navigator.isSettingsOpen,
                    embedsNavigationStack: false,
                    onExternalRoute: { request in openExternalSettingsRoute(request, in: workspace.navigator) }
                )
            }
        }
    }

    /// Settings rows that open another lane's screen (Decision inbox, Add Environment) go through the navigator,
    /// only once that screen is registered; until then the tap does nothing instead of tripping the navigator's
    /// unregistered-route assertion.
    static func openExternalSettingsRoute(_ request: SettingsRouteRequest, in navigator: GoatNavigator) {
        guard let name = GoatRouteName(rawValue: request.name.rawValue),
              navigator.canOpen(name),
              let route = GoatRoute.settingsPageRoute(name, GoatRouteParams(request.params))
        else { return }
        navigator.navigate(route)
    }
}
