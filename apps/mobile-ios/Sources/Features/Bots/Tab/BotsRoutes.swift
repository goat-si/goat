import Foundation

public struct NewBotRequest: Sendable, Equatable {
    public var machineID: String
    public var name: String
    public var purpose: String
    public var shapeID: String
    /// Nil while the person has not chosen one (RN MobileBotProfileSheet.tsx:196-197); the name then decides.
    public var colorHex: String?
    /// Nil starts the bot on the main bot's model.
    public var model: SettingsBotModelChoice?
    /// A picture already on that computer (`/api/bots/avatars/…`).
    public var imagePath: String?
    public var imageCrop: String

    public init(
        machineID: String, name: String, purpose: String, shapeID: String, colorHex: String? = nil,
        model: SettingsBotModelChoice? = nil, imagePath: String? = nil, imageCrop: String = "circle"
    ) {
        self.machineID = machineID
        self.name = name
        self.purpose = purpose
        self.shapeID = shapeID
        self.colorHex = colorHex
        self.model = model
        self.imagePath = imagePath
        self.imageCrop = imageCrop
    }
}

public struct BotCreateResult: Sendable, Equatable {
    public var botID: String
    public var machineID: String
    public var sessionThreadID: String?

    public init(botID: String, machineID: String, sessionThreadID: String?) {
        self.botID = botID
        self.machineID = machineID
        self.sessionThreadID = sessionThreadID
    }
}

/// Routes the Bots tab can reach. openMachinesSettings stays nil until the machines settings screen exists.
public struct BotsTabRoutes {
    public var openMachines: () -> Void
    public var openAddEnvironment: () -> Void
    public var openGoatBot: (String?) -> Void
    /// Opens a roster tap's GoatBot route as built by `BotsOpenRouting.goatBotRoute` (it can name the roster machine).
    public var openGoatBotRoute: (GoatRoute) -> Void = { _ in }
    public var openMachinesSettings: (() -> Void)?
    /// Opens a Settings page from Connect Apps. canOpenSettingsPage says whether that page is registered.
    var openSettingsPage: (SettingsRouteName) -> Void = { _ in }
    var canOpenSettingsPage: (SettingsRouteName) -> Bool = { _ in false }
    public var openThread: (_ threadID: String, _ machineID: String) -> Void
    public var refresh: () async -> Void
    /// Nil until the client has a create-bot call (RN `manage.create`, MobileBotCreationForm.tsx:54-74).
    public var createBot: ((NewBotRequest) async throws -> BotCreateResult)?
    /// Whether Add Environment (`SettingsEnvironmentNew`) and Machines (`SettingsEnvironments`) have registered
    /// screens. Controls that lead there are hidden until they do.
    public var addEnvironmentAvailable: () -> Bool = { true }
    public var machinesSettingsAvailable: () -> Bool = { true }

    public init(
        openMachines: @escaping () -> Void,
        openAddEnvironment: @escaping () -> Void,
        openGoatBot: @escaping (String?) -> Void,
        openMachinesSettings: (() -> Void)?,
        openThread: @escaping (_ threadID: String, _ machineID: String) -> Void,
        refresh: @escaping () async -> Void,
        createBot: ((NewBotRequest) async throws -> BotCreateResult)?
    ) {
        self.openMachines = openMachines
        self.openAddEnvironment = openAddEnvironment
        self.openGoatBot = openGoatBot
        self.openMachinesSettings = openMachinesSettings
        self.openThread = openThread
        self.refresh = refresh
        self.createBot = createBot
    }

    /// Routes through the app navigator. A route opens only once its screen is registered
    /// (`GoatNavigator.canOpen`), so an unregistered screen never trips the navigator's assertion:
    /// - GoatBot: RN `useSelectWorkspaceDetail("GoatBot")` (BotsTabScreen.tsx:445,500-510).
    /// - SettingsEnvironmentNew / SettingsEnvironments: RN `openSettings(navigation, ...)` (BotsTabScreen.tsx:444,640,771,939).
    ///   No other screen stands in: until they are registered the controls are hidden (`addEnvironmentAvailable`,
    ///   `machinesSettingsAvailable`).
    /// - The machine pill keeps the trunk's Machines sheet flag until the fleet sheet replaces it.
    @MainActor
    public static func attached(to workspace: WorkspaceViewModel) -> BotsTabRoutes {
        let navigator = workspace.navigator
        var routes = BotsTabRoutes(
            openMachines: { workspace.isMachinePickerPresented = true },
            openAddEnvironment: {
                guard navigator.canOpen(.settingsEnvironmentNew),
                      let route = GoatRoute.settingsPageRoute(.settingsEnvironmentNew) else { return }
                navigator.openSettings(route)
            },
            openGoatBot: { botID in
                guard navigator.canOpen(.goatBot) else { return }
                navigator.selectDetail(.goatBot(botId: botID))
            },
            openMachinesSettings: {
                guard navigator.canOpen(.settingsEnvironments),
                      let route = GoatRoute.settingsPageRoute(.settingsEnvironments) else { return }
                navigator.openSettings(route)
            },
            openThread: { threadID, machineID in
                workspace.openThread(id: threadID, machineID: machineID)
            },
            refresh: { await workspace.refresh() },
            // Live/cutover clients support `create_bot`; PreviewGoatCoreClient stays nil so Create stays disabled in Preview.
            createBot: workspace.client is PreviewGoatCoreClient ? nil : { [weak workspace] request in
                guard let workspace else {
                    throw GoatCoreError.coreBindingNotAttached(operation: "createBotProfile")
                }
                let result = try await workspace.client.createBotProfile(request)
                await workspace.refresh()
                return result
            }
        )
        routes.canOpenSettingsPage = { name in GoatRouteName(rawValue: name.rawValue).map(navigator.canOpen) ?? false }
        routes.openSettingsPage = { name in GoatAppDestinations.openSettingsRoute(SettingsRouteRequest(name), in: navigator) }
        routes.addEnvironmentAvailable = { navigator.canOpen(.settingsEnvironmentNew) }
        routes.machinesSettingsAvailable = { navigator.canOpen(.settingsEnvironments) }
        routes.openGoatBotRoute = { route in
            guard navigator.canOpen(.goatBot) else { return }
            navigator.selectDetail(route)
        }
        return routes
    }
}

/// WorkspaceMuseDock.tsx opens GoatBot with no member id.
public enum BotsDockRoute {
    public static let goatBotID: String? = nil
}

@MainActor
public final class TaskBotsRecoveryScheduler: BotsRecoveryScheduling {
    private var task: Task<Void, Never>?

    public init() {}

    public func schedule(afterSeconds seconds: Int, execute: @escaping @MainActor () -> Void) {
        task?.cancel()
        task = Task { @MainActor in
            if seconds > 0 {
                try? await Task.sleep(nanoseconds: UInt64(seconds) * 1_000_000_000)
            }
            guard !Task.isCancelled else { return }
            execute()
        }
    }

    public func cancel() {
        task?.cancel()
        task = nil
    }
}
