import SwiftUI

/// Thread behavior (RN SettingsThreadsRouteScreen.tsx:39-332 and ToolCallVisibilitySection.tsx).
/// The shell supplies the Settings scope menu; this page does not own that model.
public struct SettingsThreadBehaviorPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsThreadBehaviorPageModel
    private let onOpen: (SettingsRouteRequest) -> Void
    private let toolbar: AnyView

    public init<Toolbar: View>(
        model: SettingsThreadBehaviorPageModel,
        onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in },
        @ViewBuilder toolbar: () -> Toolbar = { EmptyView() }
    ) {
        self.model = model
        self.onOpen = onOpen
        self.toolbar = AnyView(toolbar())
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        SettingsInsetList(title: SettingsRouteName.settingsThreads.localizedTitle(locale: effectiveLocale)) {
            Section {
                SettingsSymbolToggle(
                    symbol: "folder",
                    label: SettingsL10n.pair(en: "Use last project", ko: "마지막 프로젝트 사용", locale: effectiveLocale),
                    isOn: Binding(
                        get: { model.useLastProject },
                        set: { model.useLastProject = $0 }
                    )
                )
            } header: {
                Text(SettingsRouteName.settingsEnvironmentNewThreads.localizedTitle(locale: effectiveLocale))
            }
            if let favorites = model.modelFavorites {
                SettingsModelFavoritesSection(model: favorites)
            }
            Section {
                SettingsSymbolToggle(
                    symbol: "bubble.left.and.bubble.right",
                    label: SettingsL10n.pair(en: "Show GOAT Bot threads", ko: "GOAT Bot 스레드 표시", locale: effectiveLocale),
                    subtitle: model.localizedGoatBotSubtitle(locale: effectiveLocale),
                    isOn: Binding(get: { model.showGoatBotThreads }, set: { model.showGoatBotThreads = $0 })
                )
            } header: {
                Text(SettingsL10n.pair(en: "Thread list", ko: "스레드 목록", locale: effectiveLocale))
            }
            if model.showsUsageLimits {
                Section {
                    SettingsSymbolToggle(
                        symbol: "clock",
                        label: SettingsL10n.pair(en: "Resume after usage limits", ko: "사용량 제한 해제 후 재개", locale: effectiveLocale),
                        subtitle: SettingsL10n.pair(
                            en: "Automatically resume threads when their usage limits reset. You can cancel auto-resume in each thread.",
                            ko: "사용량 제한이 초기화되면 스레드를 자동으로 재개합니다. 각 스레드에서 자동 재개를 취소할 수 있습니다.",
                            locale: effectiveLocale
                        ),
                        isOn: Binding(get: { model.autoResumeLimitedThreads }, set: { value in Task { await model.setAutoResume(value) } })
                    )
                    SettingsSymbolToggle(
                        symbol: "clock",
                        label: SettingsL10n.pair(en: "Snooze until limits reset", ko: "제한 초기화까지 일시 중지", locale: effectiveLocale),
                        subtitle: SettingsL10n.pair(
                            en: "Snooze threads until their usage limits reset. Enable auto-resume to continue the agent after the reset.",
                            ko: "사용량 제한이 초기화될 때까지 스레드를 일시 중지합니다. 초기화 후 에이전트를 이어가려면 자동 재개를 켜세요.",
                            locale: effectiveLocale
                        ),
                        isOn: Binding(get: { model.snoozeLimitedThreads }, set: { value in Task { await model.setSnooze(value) } })
                    )
                } header: {
                    Text(SettingsL10n.pair(en: "Usage limits", ko: "사용량 제한", locale: effectiveLocale))
                }
                .disabled(model.hostControlsDisabled)
            }
            if model.showsAutoSettle {
                Section {
                    SettingsSymbolToggle(
                        symbol: "arrow.triangle.branch",
                        label: SettingsL10n.pair(en: "Auto-settle merged threads", ko: "병합된 스레드 자동 정리", locale: effectiveLocale),
                        isOn: Binding(get: { model.autoSettleOnMerge }, set: { value in Task { await model.setAutoSettleOnMerge(value) } })
                    )
                    SettingsSymbolToggle(
                        symbol: "clock",
                        label: SettingsL10n.pair(en: "Auto-settle inactive threads", ko: "비활성 스레드 자동 정리", locale: effectiveLocale),
                        isOn: Binding(
                            get: { model.inactiveDays != nil },
                            set: { value in Task { await model.setInactiveThreads(value) } }
                        )
                    )
                    if let label = model.localizedInactiveDaysLabel(locale: effectiveLocale), let days = model.inactiveDays {
                        Stepper(value: Binding(
                            get: { days },
                            set: { value in Task { await model.setInactiveDays(value) } }
                        ), in: 1...90) {
                            HStack {
                                Text(SettingsL10n.pair(en: "Inactive days", ko: "비활성 기간", locale: effectiveLocale)).font(.body)
                                Spacer()
                                Text(label).font(.body).foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                    }
                } header: {
                    Text(SettingsL10n.string("settings_auto_settle", en: "Auto-settle", ko: "자동 정리", locale: effectiveLocale))
                }
                .disabled(model.hostControlsDisabled)
            }
            if model.showsAcrossEnvironments {
                Section {
                    SettingsAutoSettleMismatchRow(summary: model.mismatchSummary, disabled: model.hostControlsDisabled) {
                        Task { await model.applyAutoSettleDefaults() }
                    }
                } header: {
                    Text(SettingsL10n.string("settings_across_environments", en: "Across environments", ko: "모든 환경 공통", locale: effectiveLocale))
                }
            }
            Section {
                SettingsSymbolToggle(
                    symbol: "bolt.circle",
                    label: SettingsL10n.pair(en: "Working section", ko: "작업 중 섹션", locale: effectiveLocale),
                    isOn: Binding(
                        get: { model.workingSection },
                        set: { model.workingSection = $0 }
                    )
                )
            } header: {
                Text(SettingsL10n.string("settings_beta", en: "Beta", ko: "베타", locale: effectiveLocale))
            } footer: {
                Text(model.localizedWorkingFooter(locale: effectiveLocale))
            }
            Section {
                ForEach(model.toolCallChoices(locale: effectiveLocale)) { choice in
                    SettingsMarkedChoiceRow(choice: choice) { model.selectToolCall(choice.id) }
                }
            } header: {
                Text(SettingsL10n.string("settings_beta_tool_calls_in_chat", en: "Beta: Tool calls in chat", ko: "베타: 채팅 속 도구 호출", locale: effectiveLocale))
            } footer: {
                Text(model.localizedToolCallFooter(locale: effectiveLocale))
            }
            if model.showsPlanModeNote {
                Text(SettingsL10n.pair(
                    en: "Build and Plan are available in thread settings when the selected engine supports Plan mode.",
                    ko: "선택한 엔진이 계획 모드를 지원하면 스레드 설정에서 빌드 및 계획 모드를 사용할 수 있습니다.",
                    locale: effectiveLocale
                ))
                    .font(.subheadline)
            }
        }
        .toolbar { ToolbarItem(placement: .primaryAction) { toolbar } }
        .task(id: model.hostTargetKey) { await model.loadHostSettings() }
        .alert(item: Binding(get: { model.hostError }, set: { if $0 == nil { model.dismissHostError() } })) { error in
            Alert(title: Text(error.title), message: Text(error.message))
        }
    }
}

/// "Auto-settle defaults differ" with its Apply action (Settings > Threads, across environments).
struct SettingsAutoSettleMismatchRow: View {
    @Environment(\.locale) private var locale
    let summary: String
    var disabled = false
    let apply: () -> Void
    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(alignment: .leading, spacing: 8) {
            Text(SettingsL10n.string("settings_auto_settle_defaults_differ", en: "Auto-settle defaults differ", ko: "자동 정리 기본값이 서로 달라요", locale: effectiveLocale)).font(.body)
            Text(summary).font(.subheadline)
            Button(SettingsL10n.string("settings_apply_auto_settle_defaults", en: "Apply auto-settle defaults", ko: "자동 정리 기본값 적용", locale: effectiveLocale), action: apply).disabled(disabled)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        // Text shares the row with the button: only the button acts (pass-12, RN runs only the pressed control).
        .buttonStyle(.settingsRowAction)
    }
}
