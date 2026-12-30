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
        let searches = [query, FormerKoreanWords.inCurrentWords(query)].compactMap { $0?.split(whereSeparator: \.isWhitespace) }
        guard searches.contains(where: { !$0.isEmpty }) else { return sections }
        return sections.compactMap { section in
            let rows = section.rows.filter { row in
                let aliases: String = switch row.request.name {
                case .settingsEnvironments: "machines devices fleet pair environments 연결된 호스트 기기 컴퓨터 페어링"
                case .settingsAppearance: "theme dark mode light mode font size 모양 테마 다크 라이트 글꼴 크기"
                case .settingsNotifications: "push alerts live activity 알림 푸시"
                case .settingsAccount: "sign in sign out login 계정 로그인 로그아웃"
                case .settingsThreads: "snooze auto-settle tool calls 스레드 동작 스누즈"
                case .settingsLanguage: "language locale 언어 한국어"
                case .settingsKeyboard: "keyboard 키보드"
                case .settingsMicrophone: "microphone voice 마이크 음성"
                case .settingsArchive: "archived 보관"
                case .settingsMemory: "memory 메모리"
                case .settingsAgentApprovals: "approvals leases grants revoke permissions 승인 권한 허가"
                default: ""
                }
                let label = [section.title, row.title, row.value, aliases].compactMap { $0 }.joined(separator: " ")
                return searches.contains { terms in terms.allSatisfy { label.localizedStandardContains(String($0)) } }
            }
            return rows.isEmpty ? nil : SettingsHubSection(id: section.id, title: section.title, rows: rows)
        }
    }

    public static func sections(_ input: SettingsHubInput, locale: Locale? = nil) -> [SettingsHubSection] {
        let effectiveLocale = locale ?? GoatL10n.activeLocale
        let capabilities = input.capabilities
        // RN selectedTargets: connected environments inside the scope (settings-environment-filter.tsx:123-130).
        let scopedMachines = input.machines.filter { $0.isOnline && input.scope.includes($0.id) }
        func page(_ name: SettingsRouteName, _ symbol: String, _ title: String, value: String? = nil) -> SettingsHubRow {
            SettingsHubRow(id: name.rawValue, symbol: symbol, title: title, value: value, request: SettingsRouteRequest(name))
        }
        func localized(_ key: GoatL10nKey) -> String {
            GoatL10n.string(key, locale: effectiveLocale)
        }
        func copy(en: GoatL10nSourceText, ko: String) -> String {
            GoatL10n.sourceText(en, ko: ko, locale: effectiveLocale)
        }

        // Connections (SettingsRouteScreen.tsx:139-147).
        var connections: [SettingsHubRow] = []
        if capabilities.account == true {
            connections.append(page(.settingsAccount, "person.crop.circle", localized(.settingsAccount)))
        }
        let directPairedCount = input.machines.filter(\.isDirectPaired).count
        let derivedFleetCount: Int? = input.machines.count > directPairedCount ? input.machines.count : capabilities.fleetMachineCount
        connections.append(page(.settingsEnvironments, "desktopcomputer", copy(en: "Paired hosts", ko: "연결된 호스트"),
                                value: pairedHostsValue(paired: directPairedCount, fleet: derivedFleetCount, locale: effectiveLocale)))
        connections.append(page(.settingsNotifications, "bell.badge", localized(.notificationsTitle)))

        // Interface (SettingsRouteScreen.tsx:313-326).
        var interface = [
            page(.settingsAppearance, "paintbrush", localized(.settingsAppearance)),
            page(.settingsLanguage, "globe", localized(.settingsLanguage), value: languageValue(input.preferences.resolvedLanguage, locale: effectiveLocale)),
        ]
        if input.navigationTabCount > 4 {
            interface.append(page(.settingsNavigation, "line.3.horizontal", copy(en: "Navigation tabs", ko: "탐색 탭")))
        }
        interface.append(page(.settingsKeyboard, "keyboard", copy(en: "Keyboard", ko: "키보드")))
        interface.append(page(.settingsMicrophone, "mic", copy(en: "Microphone", ko: "마이크")))

        // Automations (SettingsRouteScreen.tsx:328-339).
        var automations: [SettingsHubRow] = []
        if capabilities.goatBotHomeSupported == true {
            automations.append(page(.settingsGoatBot, "text.bubble", "GOAT Bot"))
            automations.append(page(.settingsChannels, "bubble.left.and.bubble.right", copy(en: "Channels", ko: "채널")))
            automations.append(page(.settingsConnectors, "square.grid.2x2", copy(en: "Connectors", ko: "커넥터")))
        }
        automations.append(page(.settingsAgentApprovals, "checkmark.shield", copy(en: "Agent approvals", ko: "에이전트 승인")))
        automations.append(page(.settingsDecisionInbox, "questionmark.bubble", copy(en: "Decision inbox", ko: "결정 요청함")))

        // Projects & threads (SettingsRouteScreen.tsx:341-355).
        var projects: [SettingsHubRow] = []
        if let key = input.scope.selectedProjectKey {
            let label = capabilities.projectGroups?.first { $0.key == key }?.label ?? copy(en: "Unavailable project", ko: "사용할 수 없는 프로젝트")
            projects.append(page(.settingsProjectOverview, "folder", copy(en: "Overview", ko: "개요"), value: label))
        }
        projects.append(page(.settingsOrganization, "folder", copy(en: "Project grouping", ko: "프로젝트 묶기")))
        projects.append(page(.settingsThreads, "text.bubble", copy(en: "Thread behavior", ko: "스레드 동작")))
        projects.append(page(.settingsFollowUp, "arrow.turn.left.up", copy(en: "Follow-ups", ko: "후속 메시지")))
        projects.append(page(.settingsArchive, "archivebox", localized(.threadsArchivedTitle)))
        // GOAT 2 hosts keep Memory with projects (SettingsRouteScreen.tsx:350-351, SettingsMemoryEntryPoints.tsx:40-55).
        if let reachable = capabilities.memoryReachableMachineIDs {
            let memoryTitle = localized(.memoryTitle)
            for machine in scopedMachines where reachable.contains(machine.id) {
                projects.append(SettingsHubRow(
                    id: "memory-\(machine.id)", symbol: "book", title: "\(memoryTitle) · \(machine.label)", value: nil,
                    request: SettingsRouteRequest(.settingsMemory, params: ["environmentId": machine.id])
                ))
            }
        }

        return [
            SettingsHubSection(id: "connections", title: copy(en: "Connections", ko: "연결"), rows: connections),
            SettingsHubSection(id: "interface", title: localized(.settingsInterface), rows: interface),
            SettingsHubSection(id: "automations", title: copy(en: "Automations", ko: "자동화"), rows: automations),
            SettingsHubSection(id: "projects", title: copy(en: "Projects & threads", ko: "프로젝트 및 스레드"), rows: projects),
            SettingsHubSection(id: "app", title: copy(en: "App", ko: "앱"), rows: [page(.settingsAbout, "info.circle", copy(en: "About GOAT2", ko: "GOAT2 정보"))]),
        ]
    }

    /// SettingsRouteScreen.tsx:200-212.
    static func pairedHostsValue(paired: Int, fleet: Int?, locale: Locale = GoatL10n.activeLocale) -> String {
        if paired == 0 { return GoatL10n.string(.commonNone, locale: locale) }
        if let fleet, fleet > paired {
            return GoatL10n.sourceText("\(paired) · \(fleet) in fleet", locale: locale)
        }
        return "\(paired)"
    }

    /// SettingsRouteScreen.tsx:316-320: a supported locale shows its own name, anything else "System default".
    static func languageValue(_ language: String, locale: Locale = GoatL10n.activeLocale) -> String {
        nativeLanguageNames[language] ?? GoatL10n.sourceText("System default", locale: locale)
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
