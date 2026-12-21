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

    public init(
        name: String,
        displayName: String? = nil,
        description: String? = nil,
        shortDescription: String? = nil,
        path: String,
        scope: String? = nil,
        enabled: Bool = true,
        userInvocable: Bool = true,
        userInvocationOnly: Bool = false,
        providerInstanceID: String,
        driver: String
    ) {
        self.name = name
        self.displayName = displayName
        self.description = description
        self.shortDescription = shortDescription
        self.path = path
        self.scope = scope
        self.enabled = enabled
        self.userInvocable = userInvocable
        self.userInvocationOnly = userInvocationOnly
        self.providerInstanceID = providerInstanceID
        self.driver = driver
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

/// One desktop application entry returned by `list_desktop_apps` (or fallback `list_computer_use_apps`)
/// for the `@app:` composer mention menu.
public struct ComposerDesktopAppItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let bundleID: String?
    public let aliases: [String]
    public let running: Bool
    public let frontmost: Bool
    public let installed: Bool
    public let alwaysAllowed: Bool

    public init(
        id: String,
        name: String,
        bundleID: String? = nil,
        aliases: [String] = [],
        running: Bool = false,
        frontmost: Bool = false,
        installed: Bool = true,
        alwaysAllowed: Bool = false
    ) {
        self.id = id
        self.name = name
        self.bundleID = bundleID
        self.aliases = aliases
        self.running = running
        self.frontmost = frontmost
        self.installed = installed
        self.alwaysAllowed = alwaysAllowed
    }
}

/// Result of querying desktop apps for `@app:` mentions on a host.
public struct ComposerDesktopAppsResult: Sendable, Equatable {
    public let apps: [ComposerDesktopAppItem]
    public let computerUseEnabled: Bool
    public let unavailableReason: String?

    public init(
        apps: [ComposerDesktopAppItem],
        computerUseEnabled: Bool = true,
        unavailableReason: String? = nil
    ) {
        self.apps = apps
        self.computerUseEnabled = computerUseEnabled
        self.unavailableReason = unavailableReason
    }
}

/// Host Computer Use readiness snapshot for gating `@Computer` and `@app:` in the `@` mention menu.
public struct ComposerComputerUseAvailability: Sendable, Equatable {
    public let isAvailable: Bool
    public let unavailableReason: String?

    public static let available = ComposerComputerUseAvailability(isAvailable: true, unavailableReason: nil)

    public init(isAvailable: Bool, unavailableReason: String? = nil) {
        self.isAvailable = isAvailable
        self.unavailableReason = unavailableReason
    }
}

/// Thread-safe store of `HostFrame::Providers` slash commands, provider skills, and plan-mode flags,
/// owned by `LiveHostCatalogStore` (`W5-P0-6` & `W5-P0-1`).
final class LiveProviderSlashCommandsStore: @unchecked Sendable {
    private let lock = NSLock()
    private var entriesByEnv: [String: [LiveProviderSlashCatalogEntry]] = [:]

    func clearEnvironment(_ environmentID: String) {
        lock.withLock {
            _ = entriesByEnv.removeValue(forKey: environmentID)
        }
    }

    @discardableResult
    func updateProviders(from root: [String: Any], environmentID: String) -> Bool {
        guard let providers = root["providers"] as? [[String: Any]] else { return false }
        let targetEnv = LiveHostCatalogStore.nonEmpty((root["machine"] as? [String: Any])?["nodeId"]) ?? environmentID
        var parsed: [LiveProviderSlashCatalogEntry] = []
        parsed.reserveCapacity(providers.count)

        for provider in providers {
            if let enabled = provider["enabled"] as? Bool, !enabled { continue }
            let instanceID = LiveHostCatalogStore.nonEmpty(provider["instanceId"])
                ?? LiveHostCatalogStore.nonEmpty(provider["driver"])
                ?? ""
            let driver = LiveHostCatalogStore.nonEmpty(provider["driver"]) ?? instanceID
            guard !instanceID.isEmpty || !driver.isEmpty else { continue }
            let displayName = LiveHostCatalogStore.nonEmpty(provider["displayName"]) ?? driver.capitalized
            let showsToggle = (provider["showInteractionModeToggle"] as? Bool) ?? false
            let planModeObj = provider["planMode"] as? [String: Any]
            let planModeSupported = (planModeObj?["supported"] as? Bool) ?? false
            let probe = provider["probe"] as? [String: Any]

            let directCommands = Self.parseSlashCommands(provider["slashCommands"])
            let probeCommands = Self.parseSlashCommands(probe?["slashCommands"])
            let mergedCommands = Self.dedupeSlashCommands(directCommands + probeCommands)

            let directSkills = Self.parseSkills(provider["skills"], instanceID: instanceID, driver: driver)
            let probeSkills = Self.parseSkills(probe?["skills"], instanceID: instanceID, driver: driver)
            let mergedSkills = Self.dedupeSkills(directSkills + probeSkills)

            let snapshots = Self.parseWorkspaceSnapshots(
                provider["workspaceSnapshots"],
                instanceID: instanceID,
                driver: driver
            )

            parsed.append(LiveProviderSlashCatalogEntry(
                instanceID: instanceID,
                driver: driver,
                displayName: displayName,
                showInteractionModeToggle: showsToggle,
                planModeSupported: planModeSupported,
                slashCommands: mergedCommands,
                skills: mergedSkills,
                workspaceSnapshots: snapshots
            ))
        }

        return lock.withLock {
            let changed = entriesByEnv[targetEnv] != parsed
            entriesByEnv[targetEnv] = parsed
            return changed
        }
    }

    func slashCommands(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?,
        cwd: String?
    ) -> [ComposerProviderSlashCommand] {
        let entries = lock.withLock { entriesByEnv[environmentID] ?? [] }
        guard let provider = Self.matchProvider(
            in: entries,
            instanceID: providerInstanceID,
            driver: driver
        ) else {
            return []
        }
        if let snapshot = Self.matchSnapshot(in: provider.workspaceSnapshots, cwd: cwd) {
            if !snapshot.slashCommands.isEmpty || !snapshot.slashCommandsPending {
                return snapshot.slashCommands
            }
        }
        return provider.slashCommands
    }

    func skills(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?,
        cwd: String?
    ) -> [LiveProviderSkillRecord] {
        let entries = lock.withLock { entriesByEnv[environmentID] ?? [] }
        guard !entries.isEmpty else { return [] }
        let preferred = Self.matchProvider(in: entries, instanceID: providerInstanceID, driver: driver)
        var ordered: [LiveProviderSkillRecord] = []
        if let preferred {
            if let snapshot = Self.matchSnapshot(in: preferred.workspaceSnapshots, cwd: cwd),
               !snapshot.skills.isEmpty {
                ordered.append(contentsOf: snapshot.skills)
            } else {
                ordered.append(contentsOf: preferred.skills)
            }
        }
        for entry in entries where entry.instanceID != preferred?.instanceID {
            if let snapshot = Self.matchSnapshot(in: entry.workspaceSnapshots, cwd: cwd),
               !snapshot.skills.isEmpty {
                ordered.append(contentsOf: snapshot.skills)
            } else {
                ordered.append(contentsOf: entry.skills)
            }
        }
        return Self.dedupeSkills(ordered)
    }

    func providerOffersPlan(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?
    ) -> Bool {
        let entries = lock.withLock { entriesByEnv[environmentID] ?? [] }
        guard let provider = Self.matchProvider(in: entries, instanceID: providerInstanceID, driver: driver) else {
            return false
        }
        return provider.showInteractionModeToggle || provider.planModeSupported
    }

    // MARK: - Parsers & Matchers

    private static func matchProvider(
        in entries: [LiveProviderSlashCatalogEntry],
        instanceID: String?,
        driver: String?
    ) -> LiveProviderSlashCatalogEntry? {
        if let id = instanceID?.trimmingCharacters(in: .whitespacesAndNewlines), !id.isEmpty,
           let matched = entries.first(where: { $0.instanceID == id }) {
            return matched
        }
        if let drv = driver?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), !drv.isEmpty,
           let matched = entries.first(where: { $0.driver.lowercased() == drv }) {
            return matched
        }
        return entries.first(where: { !$0.slashCommands.isEmpty || !$0.workspaceSnapshots.isEmpty }) ?? entries.first
    }

    private static func normalizeCwd(_ raw: String?) -> String? {
        guard let raw else { return nil }
        var trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        while trimmed.count > 1 && trimmed.hasSuffix("/") {
            trimmed.removeLast()
        }
        return trimmed.isEmpty ? nil : trimmed
    }

    private static func matchSnapshot(
        in snapshots: [LiveProviderWorkspaceSlashSnapshot],
        cwd: String?
    ) -> LiveProviderWorkspaceSlashSnapshot? {
        guard let target = normalizeCwd(cwd) else { return nil }
        return snapshots.first { normalizeCwd($0.cwd) == target }
    }

    private static func parseSlashCommands(_ raw: Any?) -> [ComposerProviderSlashCommand] {
        guard let list = raw as? [[String: Any]] else { return [] }
        var out: [ComposerProviderSlashCommand] = []
        out.reserveCapacity(list.count)
        for item in list {
            guard let rawName = LiveHostCatalogStore.nonEmpty(item["name"]) else { continue }
            var cleanName = rawName
            while cleanName.hasPrefix("/") { cleanName.removeFirst() }
            cleanName = cleanName.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !cleanName.isEmpty else { continue }
            let desc = (item["description"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            out.append(ComposerProviderSlashCommand(name: cleanName, description: desc))
        }
        return dedupeSlashCommands(out)
    }

    private static func dedupeSlashCommands(_ list: [ComposerProviderSlashCommand]) -> [ComposerProviderSlashCommand] {
        var seen = Set<String>()
        var result: [ComposerProviderSlashCommand] = []
        result.reserveCapacity(list.count)
        for cmd in list {
            let key = cmd.name.lowercased()
            if seen.insert(key).inserted {
                result.append(cmd)
            }
        }
        return result
    }

    private static func parseSkills(
        _ raw: Any?,
        instanceID: String,
        driver: String
    ) -> [LiveProviderSkillRecord] {
        guard let list = raw as? [[String: Any]] else { return [] }
        var out: [LiveProviderSkillRecord] = []
        out.reserveCapacity(list.count)
        for item in list {
            guard let name = LiveHostCatalogStore.nonEmpty(item["name"]) else { continue }
            let path = (item["path"] as? String) ?? ""
            let scope = LiveHostCatalogStore.nonEmpty(item["scope"])
            let enabled = (item["enabled"] as? Bool) ?? true
            let userInvocable = (item["userInvocable"] as? Bool) ?? true
            let userInvocationOnly = (item["userInvocationOnly"] as? Bool) ?? false
            out.append(LiveProviderSkillRecord(
                name: name,
                displayName: LiveHostCatalogStore.nonEmpty(item["displayName"]),
                description: LiveHostCatalogStore.nonEmpty(item["description"]),
                shortDescription: LiveHostCatalogStore.nonEmpty(item["shortDescription"]),
                path: path,
                scope: scope,
                enabled: enabled,
                userInvocable: userInvocable,
                userInvocationOnly: userInvocationOnly,
                providerInstanceID: instanceID,
                driver: driver
            ))
        }
        return dedupeSkills(out)
    }

    private static func dedupeSkills(_ list: [LiveProviderSkillRecord]) -> [LiveProviderSkillRecord] {
        var seen = Set<String>()
        var result: [LiveProviderSkillRecord] = []
        result.reserveCapacity(list.count)
        for skill in list {
            let key = skill.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if seen.insert(key).inserted {
                result.append(skill)
            }
        }
        return result
    }

    private static func parseWorkspaceSnapshots(
        _ raw: Any?,
        instanceID: String,
        driver: String
    ) -> [LiveProviderWorkspaceSlashSnapshot] {
        guard let list = raw as? [[String: Any]] else { return [] }
        return list.compactMap { item in
            guard let cwd = LiveHostCatalogStore.nonEmpty(item["cwd"]) else { return nil }
            let commands = parseSlashCommands(item["slashCommands"])
            let pending = (item["slashCommandsPending"] as? Bool) ?? false
            let skills = parseSkills(item["skills"], instanceID: instanceID, driver: driver)
            return LiveProviderWorkspaceSlashSnapshot(
                cwd: cwd,
                slashCommands: commands,
                slashCommandsPending: pending,
                skills: skills
            )
        }
    }
}

extension LiveHostCatalogStore {
    func providerSlashCommands(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?,
        cwd: String?
    ) -> [ComposerProviderSlashCommand] {
        providerSlashStore.slashCommands(
            environmentID: environmentID,
            providerInstanceID: providerInstanceID,
            driver: driver,
            cwd: cwd
        )
    }

    func providerSkills(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?,
        cwd: String?
    ) -> [LiveProviderSkillRecord] {
        providerSlashStore.skills(
            environmentID: environmentID,
            providerInstanceID: providerInstanceID,
            driver: driver,
            cwd: cwd
        )
    }

    func providerOffersPlan(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?
    ) -> Bool {
        providerSlashStore.providerOffersPlan(
            environmentID: environmentID,
            providerInstanceID: providerInstanceID,
            driver: driver
        )
    }
}

// MARK: - Composer Catalog & CUA Availability Protocol

/// Exposes live `HostFrame::Providers` slash commands & skills plus zero-prompt `list_desktop_apps`
/// and `computer_use_permissions` to composer menus across `LiveGoatCoreClient`,
/// `CutoverGatedGoatCoreClient`, and `DeferredLiveGoatCoreClient`.
public protocol GoatCoreComposerCatalogProviding: Sendable {
    func cachedProviderSlashCommands(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?,
        cwd: String?
    ) -> [ComposerProviderSlashCommand]

    func cachedProviderSkills(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?,
        cwd: String?
    ) -> [LiveProviderSkillRecord]

    func cachedProviderOffersPlan(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?
    ) -> Bool

    func listDesktopAppsForComposer(
        environmentID: String,
        threadID: String?
    ) async throws -> ComposerDesktopAppsResult

    func fetchComputerUseAvailability(environmentID: String) async -> ComposerComputerUseAvailability
}

private final class ComputerUseAvailabilityCache: @unchecked Sendable {
    static let shared = ComputerUseAvailabilityCache()
    private static let ttlSeconds: TimeInterval = 30
    private let lock = NSLock()
    private var entries: [String: (value: ComposerComputerUseAvailability, fetchedAt: Date)] = [:]

    func cached(for environmentID: String, now: Date = Date()) -> ComposerComputerUseAvailability? {
        lock.withLock {
            guard let entry = entries[environmentID],
                  now.timeIntervalSince(entry.fetchedAt) < Self.ttlSeconds else {
                return nil
            }
            return entry.value
        }
    }

    func store(_ value: ComposerComputerUseAvailability, for environmentID: String, now: Date = Date()) {
        lock.withLock {
            entries[environmentID] = (value, now)
        }
    }
}

extension LiveGoatCoreClient: GoatCoreComposerCatalogProviding {
    public func cachedProviderSlashCommands(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?,
        cwd: String?
    ) -> [ComposerProviderSlashCommand] {
        frames.catalog.providerSlashCommands(
            environmentID: environmentID,
            providerInstanceID: providerInstanceID,
            driver: driver,
            cwd: cwd
        )
    }

    public func cachedProviderSkills(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?,
        cwd: String?
    ) -> [LiveProviderSkillRecord] {
        frames.catalog.providerSkills(
            environmentID: environmentID,
            providerInstanceID: providerInstanceID,
            driver: driver,
            cwd: cwd
        )
    }

    public func cachedProviderOffersPlan(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?
    ) -> Bool {
        frames.catalog.providerOffersPlan(
            environmentID: environmentID,
            providerInstanceID: providerInstanceID,
            driver: driver
        )
    }

    public func listDesktopAppsForComposer(
        environmentID: String,
        threadID: String?
    ) async throws -> ComposerDesktopAppsResult {
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        var params: [String: Any] = [:]
        if let tid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty {
            params["threadId"] = HostScopedThreadID.rawThreadID(from: tid)
        }
        do {
            let raw = try await performCanonicalRPC(
                environmentID: envID,
                method: "list_desktop_apps",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
            let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
            let listing = (root["desktopApps"] as? [String: Any]) ?? root
            return Self.parseDesktopAppsListing(listing)
        } catch {
            // Older hosts without `list_desktop_apps` still serve `list_computer_use_apps` per thread.
            if let tid = threadID, !tid.isEmpty,
               let fallback = try? await listComputerUseApps(threadID: tid) {
                let items = fallback.apps.map { name in
                    ComposerDesktopAppItem(
                        id: name,
                        name: name,
                        bundleID: nil,
                        aliases: [name],
                        running: true,
                        frontmost: false,
                        installed: true,
                        alwaysAllowed: true
                    )
                }
                return ComposerDesktopAppsResult(apps: items, computerUseEnabled: true, unavailableReason: nil)
            }
            throw error
        }
    }

    public func fetchComputerUseAvailability(environmentID: String) async -> ComposerComputerUseAvailability {
        let resolvedEnv = (try? resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)) ?? environmentID
        guard !resolvedEnv.isEmpty else { return .available }
        if let cached = ComputerUseAvailabilityCache.shared.cached(for: resolvedEnv) {
            return cached
        }
        guard let raw = try? await performCanonicalRPC(
            environmentID: resolvedEnv,
            method: "computer_use_permissions",
            paramsJSON: "{}",
            clientRequestID: UUID().uuidString
        ) else {
            return .available
        }
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let perms = (root["computerUsePermissions"] as? [String: Any]) ?? root
        let availability = Self.parseComputerUseAvailability(from: perms)
        ComputerUseAvailabilityCache.shared.store(availability, for: resolvedEnv)
        return availability
    }

    static func parseDesktopAppsListing(_ listing: [String: Any]) -> ComposerDesktopAppsResult {
        let enabled = (listing["computerUseEnabled"] as? Bool) ?? true
        let rawReason = (listing["unavailableReason"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let reason: String? = {
            if !enabled {
                return "Computer use is off for this host."
            }
            guard let rawReason, !rawReason.isEmpty else { return nil }
            switch rawReason.lowercased() {
            case "disabled", "computer_use_disabled": return "Computer use is off for this host."
            case "unsupported_platform", "platform_unsupported": return "Computer use isn't available on this host."
            case "permission_missing": return "Computer use needs permissions on this host."
            default: return rawReason
            }
        }()
        let rawApps = (listing["apps"] as? [[String: Any]]) ?? []
        let items: [ComposerDesktopAppItem] = rawApps.compactMap { obj in
            guard let id = LiveHostCatalogStore.nonEmpty(obj["id"]),
                  let name = LiveHostCatalogStore.nonEmpty(obj["name"]) else { return nil }
            let bundleID = LiveHostCatalogStore.nonEmpty(obj["bundleId"])
            let aliases = (obj["aliases"] as? [String]) ?? []
            let running = (obj["running"] as? Bool) ?? false
            let frontmost = (obj["frontmost"] as? Bool) ?? false
            let installed = (obj["installed"] as? Bool) ?? true
            let alwaysAllowed = (obj["alwaysAllowed"] as? Bool) ?? false
            return ComposerDesktopAppItem(
                id: id,
                name: name,
                bundleID: bundleID,
                aliases: aliases,
                running: running,
                frontmost: frontmost,
                installed: installed,
                alwaysAllowed: alwaysAllowed
            )
        }
        return ComposerDesktopAppsResult(apps: items, computerUseEnabled: enabled, unavailableReason: reason)
    }

    static func parseComputerUseAvailability(from perms: [String: Any]) -> ComposerComputerUseAvailability {
        let enabled = (perms["enabled"] as? Bool) ?? (perms["computerUseEnabled"] as? Bool) ?? true
        if !enabled {
            return ComposerComputerUseAvailability(
                isAvailable: false,
                unavailableReason: "Computer use is off for this host."
            )
        }
        let platform = (perms["platform"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if platform == "other" {
            let reason = LiveHostCatalogStore.nonEmpty(perms["nextStep"])
                ?? "Computer use isn't available on this host."
            return ComposerComputerUseAvailability(isAvailable: false, unavailableReason: reason)
        }
        let state = (perms["state"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let driverState = (perms["driverState"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if let state, state != "ready" && state != "partial" {
            let reason: String
            switch state {
            case "driver_unavailable": reason = "Computer use driver is unavailable on this computer."
            case "helper_unreachable": reason = "Computer use helper is unreachable on this computer."
            case "identity_unverified": reason = "Computer use helper signing identity could not be verified."
            case "permission_missing": reason = LiveHostCatalogStore.nonEmpty(perms["nextStep"]) ?? "Computer use needs permissions on this computer."
            default: reason = LiveHostCatalogStore.nonEmpty(perms["nextStep"]) ?? "Computer use is not ready on this computer."
            }
            return ComposerComputerUseAvailability(isAvailable: false, unavailableReason: reason)
        }
        if driverState == "missing" || driverState == "not_installed" {
            return ComposerComputerUseAvailability(
                isAvailable: false,
                unavailableReason: "Computer use driver is not ready on this computer."
            )
        }
        return .available
    }
}

extension CutoverGatedGoatCoreClient: GoatCoreComposerCatalogProviding {
    public func cachedProviderSlashCommands(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?,
        cwd: String?
    ) -> [ComposerProviderSlashCommand] {
        (readyForwardingTarget as? any GoatCoreComposerCatalogProviding)?
            .cachedProviderSlashCommands(
                environmentID: environmentID,
                providerInstanceID: providerInstanceID,
                driver: driver,
                cwd: cwd
            ) ?? []
    }

    public func cachedProviderSkills(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?,
        cwd: String?
    ) -> [LiveProviderSkillRecord] {
        (readyForwardingTarget as? any GoatCoreComposerCatalogProviding)?
            .cachedProviderSkills(
                environmentID: environmentID,
                providerInstanceID: providerInstanceID,
                driver: driver,
                cwd: cwd
            ) ?? []
    }

    public func cachedProviderOffersPlan(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?
    ) -> Bool {
        (readyForwardingTarget as? any GoatCoreComposerCatalogProviding)?
            .cachedProviderOffersPlan(
                environmentID: environmentID,
                providerInstanceID: providerInstanceID,
                driver: driver
            ) ?? false
    }

    public func listDesktopAppsForComposer(
        environmentID: String,
        threadID: String?
    ) async throws -> ComposerDesktopAppsResult {
        try await gated("loading desktop apps") { underlying in
            guard let catalog = underlying as? any GoatCoreComposerCatalogProviding else {
                throw GoatCoreError.coreBindingNotAttached(operation: "listDesktopAppsForComposer")
            }
            return try await catalog.listDesktopAppsForComposer(environmentID: environmentID, threadID: threadID)
        }
    }

    public func fetchComputerUseAvailability(environmentID: String) async -> ComposerComputerUseAvailability {
        guard let catalog = (try? await forwardingTarget(operation: "checking computer use")) as? any GoatCoreComposerCatalogProviding else {
            return .available
        }
        return await catalog.fetchComputerUseAvailability(environmentID: environmentID)
    }
}

extension DeferredLiveGoatCoreClient: GoatCoreComposerCatalogProviding {
    public func cachedProviderSlashCommands(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?,
        cwd: String?
    ) -> [ComposerProviderSlashCommand] {
        (resolvedClientIfReady() as? any GoatCoreComposerCatalogProviding)?
            .cachedProviderSlashCommands(
                environmentID: environmentID,
                providerInstanceID: providerInstanceID,
                driver: driver,
                cwd: cwd
            ) ?? []
    }

    public func cachedProviderSkills(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?,
        cwd: String?
    ) -> [LiveProviderSkillRecord] {
        (resolvedClientIfReady() as? any GoatCoreComposerCatalogProviding)?
            .cachedProviderSkills(
                environmentID: environmentID,
                providerInstanceID: providerInstanceID,
                driver: driver,
                cwd: cwd
            ) ?? []
    }

    public func cachedProviderOffersPlan(
        environmentID: String,
        providerInstanceID: String?,
        driver: String?
    ) -> Bool {
        (resolvedClientIfReady() as? any GoatCoreComposerCatalogProviding)?
            .cachedProviderOffersPlan(
                environmentID: environmentID,
                providerInstanceID: providerInstanceID,
                driver: driver
            ) ?? false
    }

    public func listDesktopAppsForComposer(
        environmentID: String,
        threadID: String?
    ) async throws -> ComposerDesktopAppsResult {
        guard let catalog = resolveForPenPairing() as? any GoatCoreComposerCatalogProviding else {
            throw GoatCoreError.coreBindingNotAttached(operation: "listDesktopAppsForComposer")
        }
        return try await catalog.listDesktopAppsForComposer(environmentID: environmentID, threadID: threadID)
    }

    public func fetchComputerUseAvailability(environmentID: String) async -> ComposerComputerUseAvailability {
        guard let catalog = resolveForPenPairing() as? any GoatCoreComposerCatalogProviding else {
            return .available
        }
        return await catalog.fetchComputerUseAvailability(environmentID: environmentID)
    }
}
