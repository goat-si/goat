import SwiftUI

/// Navigation tabs settings page (`SettingsNavigationRouteScreen.tsx`).
/// Shows the current mobile workspace tab order and explains when tab customization unlocks.
public struct SettingsNavigationPage: View {
    private struct TabItem: Identifiable {
        let id: String
        let symbol: String
        let titleKey: GoatL10nKey
    }

    private static let mobileTabs: [TabItem] = [
        TabItem(id: "bots", symbol: "sparkles", titleKey: .tabBots),
        TabItem(id: "threads", symbol: "bubble.left.and.bubble.right", titleKey: .tabThreads),
        TabItem(id: "inbox", symbol: "tray", titleKey: .tabInbox),
        TabItem(id: "library", symbol: "books.vertical", titleKey: .tabLibrary),
    ]

    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    public init() {}

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var isKorean: Bool {
        GoatL10n.isKoreanLocale(effectiveLocale)
    }

    public var body: some View {
        SettingsInsetList(title: SettingsRouteName.settingsNavigation.localizedTitle(locale: effectiveLocale)) {
            Section {
                ForEach(Array(Self.mobileTabs.enumerated()), id: \.element.id) { index, tab in
                    HStack(spacing: 12) {
                        Image(systemName: tab.symbol)
                            .font(.body)
                            .foregroundStyle(palette.icon.color)
                            .frame(width: 24)
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(GoatL10n.string(tab.titleKey, locale: effectiveLocale))
                                .goatFont(.body)
                                .foregroundStyle(palette.foreground.color)
                            Text(isKorean ? "탭 \(index + 1)" : "Tab \(index + 1)")
                                .goatFont(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        Spacer(minLength: 8)
                    }
                    .listRowBackground(palette.card.color)
                }
            } header: {
                Text(isKorean ? "탭 순서" : "Tab order")
                    .goatFont(.caption, emphasized: true)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textCase(nil)
            } footer: {
                Text(
                    isKorean
                        ? "설정을 포함해 섹션이 여섯 개 이상일 때 탭 사용자 지정을 사용할 수 있어요."
                        : "Tab customization becomes available when there are six sections, including Settings."
                )
                .goatFont(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            }
        }
    }
}

/// Destination for host-level environment control routes (`.settingsEnvironmentNewThreads`,
/// `.settingsEnvironmentSourceControl`, `.settingsEnvironmentAgentBehavior`, `.settingsEnvironmentMaintenance`)
/// so deep links and connector links resolve cleanly to target-machine status and related GOAT 2 settings.
public struct SettingsEnvironmentControlsPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    public let route: SettingsRouteName
    public let focusedEnvironmentID: String?
    public let machines: [SettingsMachineRecord]
    private let canOpen: @MainActor (SettingsRouteName) -> Bool
    private let onOpen: @MainActor (SettingsRouteRequest) -> Void

    public init(
        route: SettingsRouteName,
        focusedEnvironmentID: String? = nil,
        machines: [SettingsMachineRecord] = [],
        canOpen: @escaping @MainActor (SettingsRouteName) -> Bool = { _ in false },
        onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void = { _ in }
    ) {
        self.route = route
        self.focusedEnvironmentID = focusedEnvironmentID
        self.machines = machines
        self.canOpen = canOpen
        self.onOpen = onOpen
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var isKorean: Bool {
        GoatL10n.isKoreanLocale(effectiveLocale)
    }

    private var displayedMachines: [SettingsMachineRecord] {
        if let focusedEnvironmentID, !focusedEnvironmentID.isEmpty,
           let matched = machines.first(where: { $0.id == focusedEnvironmentID }) {
            return [matched]
        }
        return machines
    }

    private var relatedRoutes: [(route: SettingsRouteName, symbol: String)] {
        let candidates: [(SettingsRouteName, String)] = switch route {
        case .settingsEnvironmentNewThreads:
            [
                (.settingsThreads, "text.bubble"),
                (.settingsProjectGrouping, "folder"),
                (.settingsEnvironments, "desktopcomputer"),
            ]
        case .settingsEnvironmentSourceControl:
            [
                (.settingsEnvironments, "desktopcomputer"),
                (.settingsConnectors, "square.grid.2x2"),
            ]
        case .settingsEnvironmentAgentBehavior:
            [
                (.settingsThreads, "text.bubble"),
                (.settingsFollowUp, "arrow.turn.left.up"),
                (.settingsGoatBot, "sparkles"),
                (.settingsEnvironments, "desktopcomputer"),
            ]
        case .settingsEnvironmentMaintenance:
            [
                (.settingsEnvironments, "desktopcomputer"),
                (.settingsClientStorage, "internaldrive"),
                (.settingsDiagnostics, "stethoscope"),
            ]
        default:
            [(.settingsEnvironments, "desktopcomputer")]
        }
        return candidates.filter { canOpen($0.0) }
    }

    private var summaryCopy: String {
        switch route {
        case .settingsEnvironmentNewThreads:
            return isKorean
                ? "새 스레드의 기본 워크스페이스, 워크트리 및 런타임 모드는 연결된 GOAT 2 호스트에서 관리돼요."
                : "Default workspace, worktree, and runtime settings for new threads are managed on each connected GOAT 2 host."
        case .settingsEnvironmentSourceControl:
            return isKorean
                ? "자동 풀, 브랜치 이름 규칙 및 병합 기본값은 연결된 GOAT 2 호스트의 저장소 설정에서 관리돼요."
                : "Auto-pull, branch naming, and merge defaults are managed in your connected GOAT 2 host's repository settings."
        case .settingsEnvironmentAgentBehavior:
            return isKorean
                ? "응답 스트리밍, 상시 지침 및 호스트 브라우저/터미널 권한은 연결된 GOAT 2 호스트에서 구성해요."
                : "Response streaming, standing instructions, and host browser or terminal access are configured on your connected GOAT 2 host."
        case .settingsEnvironmentMaintenance:
            return isKorean
                ? "서버 업데이트 동작 및 호스트 유지 관리 옵션은 연결된 GOAT 2 호스트에서 직접 관리돼요."
                : "Server update behavior and host maintenance options are managed directly on your connected GOAT 2 host."
        default:
            return isKorean
                ? "이 호스트 설정은 연결된 GOAT 2 컴퓨터에서 관리돼요."
                : "These host controls are managed on your connected GOAT 2 computer."
        }
    }

    public var body: some View {
        SettingsInsetList(title: route.localizedTitle(locale: effectiveLocale)) {
            Section {
                Text(summaryCopy)
                    .goatFont(.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                    .listRowBackground(palette.card.color)
            } header: {
                sectionHeader(isKorean ? "호스트 설정" : "Host settings")
            }

            if !displayedMachines.isEmpty {
                Section {
                    ForEach(displayedMachines) { machine in
                        let statusLabel = machine.isOnline
                            ? GoatL10n.string(.commonOnline, locale: effectiveLocale)
                            : GoatL10n.string(.commonOffline, locale: effectiveLocale)
                        if canOpen(.settingsEnvironmentDetail) {
                            Button {
                                onOpen(SettingsRouteRequest(.settingsEnvironmentDetail, params: ["environmentId": machine.id]))
                            } label: {
                                machineRow(label: machine.label, status: statusLabel, showsChevron: true)
                            }
                            .buttonStyle(.plain)
                            .listRowBackground(palette.card.color)
                        } else {
                            machineRow(label: machine.label, status: statusLabel, showsChevron: false)
                                .listRowBackground(palette.card.color)
                        }
                    }
                } header: {
                    sectionHeader(GoatL10n.string(.machinesTitle, locale: effectiveLocale))
                }
            }

            if !relatedRoutes.isEmpty {
                Section {
                    ForEach(relatedRoutes, id: \.route) { item in
                        Button {
                            onOpen(SettingsRouteRequest(item.route))
                        } label: {
                            HStack(spacing: 12) {
                                Image(systemName: item.symbol)
                                    .font(.body)
                                    .foregroundStyle(palette.icon.color)
                                    .frame(width: 24)
                                    .accessibilityHidden(true)
                                Text(item.route.localizedTitle(locale: effectiveLocale))
                                    .goatFont(.body)
                                    .foregroundStyle(palette.foreground.color)
                                Spacer(minLength: 8)
                                Image(systemName: "chevron.right")
                                    .font(.footnote.weight(.semibold))
                                    .foregroundStyle(palette.iconMuted.color)
                                    .accessibilityHidden(true)
                            }
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .listRowBackground(palette.card.color)
                    }
                } header: {
                    sectionHeader(isKorean ? "관련 설정" : "Related settings")
                }
            }
        }
    }

    private func sectionHeader(_ text: String) -> some View {
        Text(text)
            .goatFont(.caption, emphasized: true)
            .foregroundStyle(palette.foregroundMuted.color)
            .textCase(nil)
    }

    private func machineRow(label: String, status: String, showsChevron: Bool) -> some View {
        HStack(spacing: 12) {
            Image(systemName: "desktopcomputer")
                .font(.body)
                .foregroundStyle(palette.icon.color)
                .frame(width: 24)
                .accessibilityHidden(true)
            Text(label)
                .goatFont(.body)
                .foregroundStyle(palette.foreground.color)
            Spacer(minLength: 8)
            Text(status)
                .goatFont(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            if showsChevron {
                Image(systemName: "chevron.right")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
        }
        .contentShape(Rectangle())
    }
}
