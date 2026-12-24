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
        TabItem(id: "bots", symbol: "cpu", titleKey: .tabBots),
        TabItem(id: "threads", symbol: "text.alignleft", titleKey: .tabThreads),
        TabItem(id: "inbox", symbol: "tray", titleKey: .tabInbox),
        TabItem(id: "library", symbol: "square.grid.2x2", titleKey: .tabLibrary),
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

/// Destination for all 4 writable Server Controls routes (`.settingsEnvironmentNewThreads`,
/// `.settingsEnvironmentSourceControl`, `.settingsEnvironmentAgentBehavior`, `.settingsEnvironmentMaintenance`),
/// including Computer Use controls, PR #6859 / #6753 read-only Strict Input Guards, and Built-in / Global Skills.
public struct SettingsEnvironmentControlsPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    public let route: SettingsRouteName
    public let focusedEnvironmentID: String?
    public let machines: [SettingsMachineRecord]
    private let serverModel: SettingsServerControlsModel?
    private let skillsModel: SettingsSkillsModel?
    private let canOpen: @MainActor (SettingsRouteName) -> Bool
    private let onOpen: @MainActor (SettingsRouteRequest) -> Void

    public init(
        route: SettingsRouteName,
        focusedEnvironmentID: String? = nil,
        machines: [SettingsMachineRecord] = [],
        serverModel: SettingsServerControlsModel? = nil,
        skillsModel: SettingsSkillsModel? = nil,
        canOpen: @escaping @MainActor (SettingsRouteName) -> Bool = { _ in false },
        onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void = { _ in }
    ) {
        self.route = route
        self.focusedEnvironmentID = focusedEnvironmentID
        self.machines = machines
        self.serverModel = serverModel
        self.skillsModel = skillsModel
        self.canOpen = canOpen
        self.onOpen = onOpen
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        SettingsInsetList(title: route.localizedTitle(locale: effectiveLocale)) {
            if let serverModel {
                writableContent(serverModel)
            } else {
                Section {
                    Text("Select a connected environment to manage these host settings.")
                        .goatFont(.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.card.color)
                }
            }
        }
        .task {
            await serverModel?.load()
        }
        .alert(
            serverModel?.allowedAppErrorAlert?.title ?? "",
            isPresented: Binding(
                get: { serverModel?.allowedAppErrorAlert != nil },
                set: { if !$0 { serverModel?.allowedAppErrorAlert = nil } }
            )
        ) {
            Button("OK", role: .cancel) { serverModel?.allowedAppErrorAlert = nil }
        } message: {
            Text(serverModel?.allowedAppErrorAlert?.message ?? "")
        }
    }

    @ViewBuilder
    private func writableContent(_ model: SettingsServerControlsModel) -> some View {
        if let error = model.errorMessage {
            Section {
                Text(error)
                    .font(.footnote)
                    .foregroundStyle(palette.danger.color)
                    .listRowBackground(palette.card.color)
            }
        }

        if model.isLoading && !model.hasConnectedSelection {
            Section {
                HStack(spacing: 10) {
                    ProgressView()
                    Text("Loading host settings…")
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .listRowBackground(palette.card.color)
            }
        } else if !model.hasConnectedSelection {
            Section {
                Text("Use the filter above to select a connected environment.")
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.card.color)
            }
        } else {
            if model.isComputerOnly {
                Section {
                    Text(SettingsL10n.pair(
                        en: "These settings are read-only here. Change them in GOAT on the computer.",
                        ko: "여기서는 읽기만 할 수 있습니다. 컴퓨터의 GOAT에서 변경하세요.", locale: effectiveLocale
                    ))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.card.color)
                }
            } else if !model.canWriteSettings {
                Section {
                    Text("This phone has read-only access for settings on the selected computer.")
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.card.color)
                }
            }

            switch model.page {
            case .newThreads:
                SettingsServerControlsNewThreadsSections(model: model)
            case .sourceControl:
                SettingsServerControlsSourceControlSections(model: model)
            case .agentBehavior:
                SettingsServerControlsAgentSections(model: model)
                if let skillsModel {
                    SettingsSkillsSection(model: skillsModel)
                }
            case .maintenance:
                SettingsServerControlsMaintenanceSections(
                    model: model,
                    canOpenDetail: canOpen(.settingsEnvironmentDetail),
                    onOpen: onOpen
                )
            }
        }
    }
}
