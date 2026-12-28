import Foundation

/// Provider skill record parsed from `HostFrame::Providers` (`providers[].skills`,
/// `providers[].probe.skills`, and `providers[].workspaceSnapshots[].skills`).
public struct LiveProviderSkillRecord: Sendable, Equatable, Hashable {
    public let name: String
    public let displayName: String?
    public let description: String?
    public let shortDescription: String?
    public let path: String
    public let scope: String?
    public let enabled: Bool
    public let userInvocable: Bool
    public let userInvocationOnly: Bool
    public let providerInstanceID: String
    public let driver: String
    public let source, harnessID, pluginName: String?
    public let alsoIn, alsoInHarnesses, aliases: [String]

    public init(
        name: String, displayName: String? = nil, description: String? = nil, shortDescription: String? = nil,
        path: String, scope: String? = nil, enabled: Bool = true, userInvocable: Bool = true,
        userInvocationOnly: Bool = false, providerInstanceID: String, driver: String,
        source: String? = nil, harnessID: String? = nil, pluginName: String? = nil,
        alsoIn: [String] = [], alsoInHarnesses: [String] = [], aliases: [String] = []
    ) {
        self.name = name; self.displayName = displayName; self.description = description
        self.shortDescription = shortDescription; self.path = path; self.scope = scope
        self.enabled = enabled; self.userInvocable = userInvocable
        self.userInvocationOnly = userInvocationOnly; self.providerInstanceID = providerInstanceID
        self.driver = driver
        self.source = source; self.harnessID = harnessID; self.pluginName = pluginName
        self.alsoIn = alsoIn; self.alsoInHarnesses = alsoInHarnesses; self.aliases = aliases
    }
}

/// Workspace-scoped slash commands & skills snapshot from `providers[].workspaceSnapshots[]`.
public struct LiveProviderWorkspaceSlashSnapshot: Sendable, Equatable {
    public let cwd: String
    public let slashCommands: [ComposerProviderSlashCommand]
    public let slashCommandsPending: Bool
    public let skills: [LiveProviderSkillRecord]
}

/// Per-provider catalog metadata extracted from `HostFrame::Providers`.
public struct LiveProviderSlashCatalogEntry: Sendable, Equatable {
    public let instanceID: String
    public let driver: String
    public let displayName: String
    public let showInteractionModeToggle: Bool
    public let planModeSupported: Bool
    public let slashCommands: [ComposerProviderSlashCommand]
    public let skills: [LiveProviderSkillRecord]
    public let workspaceSnapshots: [LiveProviderWorkspaceSlashSnapshot]
}

/// One desktop application entry returned by `list_desktop_apps` (or fallback `list_computer_use_apps`).
public struct ComposerDesktopAppItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let bundleID: String?
    public let aliases: [String]
    public let running: Bool
    public let frontmost: Bool
    public let installed: Bool
    public let alwaysAllowed: Bool
    public let windows: [ComposerDesktopWindow]

    public init(
        id: String, name: String, bundleID: String? = nil, aliases: [String] = [],
        running: Bool = false, frontmost: Bool = false, installed: Bool = true, alwaysAllowed: Bool = false, windows: [ComposerDesktopWindow] = []
    ) {
        self.id = id; self.name = name; self.bundleID = bundleID; self.aliases = aliases
        self.running = running; self.frontmost = frontmost; self.installed = installed
        self.alwaysAllowed = alwaysAllowed; self.windows = windows
    }
}

/// Result of querying desktop apps for `@app:` mentions on a host.
public struct ComposerDesktopAppsResult: Sendable, Equatable {
    public let apps: [ComposerDesktopAppItem]
    public let computerUseEnabled: Bool
    public let unavailableReason: String?

    public init(apps: [ComposerDesktopAppItem], computerUseEnabled: Bool = true, unavailableReason: String? = nil) {
        self.apps = apps; self.computerUseEnabled = computerUseEnabled; self.unavailableReason = unavailableReason
    }
}

/// Host Computer Use readiness snapshot for gating `@Computer` and `@app:` in the `@` mention menu.
public struct ComposerComputerUseAvailability: Sendable, Equatable {
    public let isAvailable: Bool
    public let unavailableReason: String?
    public static let available = ComposerComputerUseAvailability(isAvailable: true, unavailableReason: nil)

    public init(isAvailable: Bool, unavailableReason: String? = nil) {
        self.isAvailable = isAvailable; self.unavailableReason = unavailableReason
    }
}
