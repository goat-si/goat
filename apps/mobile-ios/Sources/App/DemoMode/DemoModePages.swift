import Foundation

extension WorkspaceViewModel {
    /// The workspace shows Demo Mode's sample data.
    var isDemoMode: Bool { (client as? PreviewGoatCoreClient)?.demoMode != nil }

    func openPairingAfterDemo() { presentPairing(route: AddEnvironmentRoute(intent: .hub)) }
}

extension SettingsPageContext {
    var isDemoMode: Bool { (client as? PreviewGoatCoreClient)?.demoMode != nil }
}

extension ThreadDetailViewModel {
    /// Live voice and private keys go to a computer and a provider, so the demo does not offer them.
    var isDemoMode: Bool { (client as? PreviewGoatCoreClient)?.demoMode != nil }
}

/// The pages of the demo: those with sample data made for it, and those that need none. Every control that opens another page
/// asks the navigator first, so it is not shown. The design fixtures behind the other pages are not meant for readers.
@MainActor
enum DemoModePages {
    static let allowed: Set<GoatRouteName> = [
        .goatBot, .thread, .threadSettingsSheet, .threadModelPicker,
        .notes, .note, .artifactViewer,
        .settings, .settingsNotifications, .settingsAppearance, .settingsLanguage, .settingsNavigation, .settingsKeyboard,
        .settingsMicrophone, .settingsThreads, .settingsFollowUp, .settingsAbout, .settingsOpenSourceLicenses, .settingsOpenSourceLicense,
        .settingsLegal,
        // These three end the demo and open the real pairing page.
        .settingsEnvironmentNew, .pair, .connectionsNew,
    ]

    static func limit(_ workspace: WorkspaceViewModel) {
        // A new thread needs a project and a computer. The sample threads can be continued.
        workspace.registerWorkspaceRoutes()
        let registry = workspace.navigator.registry
        for name in registry.registeredNames where !allowed.contains(name) { registry.unregister(name) }
        workspace.newTaskDestination = nil
        workspace.openNewTaskDraft = nil
        workspace.pendingNewTaskDrafts = nil
        workspace.newTerminalAction = nil
    }
}
