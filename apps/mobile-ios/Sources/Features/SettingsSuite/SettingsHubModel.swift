import Foundation

public struct SettingsHubRow: Identifiable, Equatable, Sendable {
    public let id: String
    public let symbol: String
    public let title: String
    public let value: String?
    public let request: SettingsRouteRequest
}

public struct SettingsHubSection: Identifiable, Equatable, Sendable {
    public let id: String
    public let title: String?
    public let rows: [SettingsHubRow]
}

public struct SettingsHubInput: Equatable, Sendable {
    public var machines: [SettingsHubMachine]
    public var capabilities: SettingsHostCapabilities
    public var scope: SettingsScopeSelection
    public var preferences: SettingsPreferenceDocument
    /// RN NAVIGATION_TAB_ORDER.length (4 on mobile; navigation-tab-order.ts:1).
    public var navigationTabCount: Int

    public init(
        machines: [SettingsHubMachine],
        capabilities: SettingsHostCapabilities,
        scope: SettingsScopeSelection = SettingsScopeSelection(),
        preferences: SettingsPreferenceDocument = SettingsPreferenceDocument(),
        navigationTabCount: Int = 4
    ) {
        self.machines = machines
        self.capabilities = capabilities
        self.scope = scope
        self.preferences = preferences
        self.navigationTabCount = navigationTabCount
    }
}

/// The Settings list (RN SettingsRouteScreen.tsx:139-398) for a client that only talks to GOAT 2 hosts:
/// resolveSettingsSurfaceVisibility (SettingsRouteScreen.logic.ts:56-91) then hides Hub devices, GOAT Connect,
/// Server settings and Scheduled tasks.
public enum SettingsHubModel {
    /// Search the already scoped rows, preserving each destination's machine and project.
    static func filtered(_ sections: [SettingsHubSection], query: String) -> [SettingsHubSection] {
        let terms = query.split(whereSeparator: { $0.isWhitespace })
        guard !terms.isEmpty else { return sections }
        return sections.compactMap { section in
            let rows = section.rows.filter { row in
                let aliases: String = switch row.request.name {
                case .settingsEnvironments: "machines devices fleet pair environments"
                case .settingsAppearance: "theme dark mode light mode font size"
                case .settingsNotifications: "push alerts live activity"
                case .settingsAccount: "sign in sign out login"
                case .settingsThreads: "snooze auto-settle tool calls"
                default: ""
                }
                let label = [section.title, row.title, row.value, aliases].compactMap { $0 }.joined(separator: " ")
                return terms.allSatisfy { label.localizedStandardContains(String($0)) }
            }
            return rows.isEmpty ? nil : SettingsHubSection(id: section.id, title: section.title, rows: rows)
        }
    }

    public static func sections(_ input: SettingsHubInput) -> [SettingsHubSection] {
        let capabilities = input.capabilities
        // RN selectedTargets: connected environments inside the scope (settings-environment-filter.tsx:123-130).
        let scopedMachines = input.machines.filter { $0.isOnline && input.scope.includes($0.id) }
        func page(_ name: SettingsRouteName, _ symbol: String, _ title: String, value: String? = nil) -> SettingsHubRow {
            SettingsHubRow(id: name.rawValue, symbol: symbol, title: title, value: value, request: SettingsRouteRequest(name))
        }

        // Connections (SettingsRouteScreen.tsx:139-147).
        var connections: [SettingsHubRow] = []
        if capabilities.account == true {
            connections.append(page(.settingsAccount, "person.crop.circle", "Account"))
        }
        connections.append(page(.settingsEnvironments, "desktopcomputer", "Paired hosts",
                                value: pairedHostsValue(paired: input.machines.count, fleet: capabilities.fleetMachineCount)))
        connections.append(page(.settingsNotifications, "bell.badge", "Notifications"))

        // Interface (SettingsRouteScreen.tsx:313-326).
        var interface = [
            page(.settingsAppearance, "paintbrush", "Appearance"),
            page(.settingsLanguage, "globe", "Language", value: languageValue(input.preferences.resolvedLanguage)),
        ]
        if input.navigationTabCount > 4 {
            interface.append(page(.settingsNavigation, "line.3.horizontal", "Navigation tabs"))
        }
        interface.append(page(.settingsKeyboard, "keyboard", "Keyboard"))
        interface.append(page(.settingsMicrophone, "mic", "Microphone"))

        // Automations (SettingsRouteScreen.tsx:328-339).
        var automations: [SettingsHubRow] = []
        if capabilities.goatBotHomeSupported == true {
            automations.append(page(.settingsGoatBot, "text.bubble", "GOAT Bot"))
            automations.append(page(.settingsChannels, "bubble.left.and.bubble.right", "Channels"))
            automations.append(page(.settingsConnectors, "square.grid.2x2", "Connectors"))
        }
        automations.append(page(.settingsDecisionInbox, "questionmark.bubble", "Decision inbox"))

        // Projects & threads (SettingsRouteScreen.tsx:341-355).
        var projects: [SettingsHubRow] = []
        if let key = input.scope.selectedProjectKey {
            let label = capabilities.projectGroups?.first { $0.key == key }?.label ?? "Unavailable project"
            projects.append(page(.settingsProjectOverview, "folder", "Overview", value: label))
        }
        projects.append(page(.settingsOrganization, "folder", "Project grouping"))
        projects.append(page(.settingsThreads, "text.bubble", "Thread behavior"))
        projects.append(page(.settingsFollowUp, "arrow.turn.left.up", "Follow-ups"))
        projects.append(page(.settingsArchive, "archivebox", "Archived threads"))
        // GOAT 2 hosts keep Memory with projects (SettingsRouteScreen.tsx:350-351, SettingsMemoryEntryPoints.tsx:40-55).
        if let reachable = capabilities.memoryReachableMachineIDs {
            for machine in scopedMachines where reachable.contains(machine.id) {
                projects.append(SettingsHubRow(
                    id: "memory-\(machine.id)", symbol: "book", title: "Memory · \(machine.label)", value: nil,
                    request: SettingsRouteRequest(.settingsMemory, params: ["environmentId": machine.id])
                ))
            }
        }

        return [
            SettingsHubSection(id: "connections", title: "Connections", rows: connections),
            SettingsHubSection(id: "interface", title: "Interface", rows: interface),
            SettingsHubSection(id: "automations", title: "Automations", rows: automations),
            SettingsHubSection(id: "projects", title: "Projects & threads", rows: projects),
            SettingsHubSection(id: "app", title: "App", rows: [page(.settingsAbout, "info.circle", "About GOAT 2")]),
        ]
    }

    /// SettingsRouteScreen.tsx:200-212.
    static func pairedHostsValue(paired: Int, fleet: Int?) -> String {
        if paired == 0 { return "None" }
        if let fleet, fleet > paired { return "\(paired) · \(fleet) in fleet" }
        return "\(paired)"
    }

    /// SettingsRouteScreen.tsx:316-320: a supported locale shows its own name, anything else "System default".
    static func languageValue(_ language: String) -> String {
        nativeLanguageNames[language] ?? "System default"
    }

    /// RN NATIVE_LANGUAGE_NAMES (packages/goat2-client/src/shared/locales.ts:4-14).
    static let nativeLanguageNames: [String: String] = [
        "en": "English",
        "de": "Deutsch",
        "es": "Español",
        "fr": "Français",
        "ja": "日本語",
        "ko": "한국어",
        "pt-BR": "Português (Brasil)",
        "ru": "Русский",
        "zh": "中文（简体）",
    ]
}
