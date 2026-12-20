import SwiftUI

/// Thread behavior (RN SettingsThreadsRouteScreen.tsx:39-332 and ToolCallVisibilitySection.tsx).
/// The shell supplies the Settings scope menu; this page does not own that model.
public struct SettingsThreadBehaviorPage: View {
    @Environment(\.goatPalette) private var palette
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
        SettingsInsetList(title: SettingsRouteName.settingsThreads.title) {
            Section {
                SettingsSymbolToggle(symbol: "folder", label: "Use last project", isOn: Binding(
                    get: { model.useLastProject },
                    set: { model.useLastProject = $0 }
                ))
            } header: {
                Text("New threads")
            }
            Section {
                SettingsSymbolToggle(
                    symbol: "bubble.left.and.bubble.right",
                    label: "Show GOAT Bot threads",
                    subtitle: model.goatBotSubtitle,
                    isOn: Binding(get: { model.showGoatBotThreads }, set: { model.showGoatBotThreads = $0 })
                )
            } header: {
                Text("Thread list")
            }
            if model.showsUsageLimits {
                Section {
                    SettingsSymbolToggle(
                        symbol: "clock",
                        label: "Resume after usage limits",
                        subtitle: "Automatically resume threads when their usage limits reset. You can cancel auto-resume in each thread.",
                        isOn: Binding(get: { model.autoResumeLimitedThreads }, set: { value in Task { await model.setAutoResume(value) } })
                    )
                    SettingsSymbolToggle(
                        symbol: "clock",
                        label: "Snooze until limits reset",
                        subtitle: "Snooze threads until their usage limits reset. Enable auto-resume to continue the agent after the reset.",
                        isOn: Binding(get: { model.snoozeLimitedThreads }, set: { value in Task { await model.setSnooze(value) } })
                    )
                } header: {
                    Text("Usage limits")
                }
                .disabled(model.hostControlsDisabled)
            }
            if model.showsAutoSettle {
                Section {
                    SettingsSymbolToggle(
                        symbol: "arrow.triangle.branch",
                        label: "Auto-settle merged threads",
                        isOn: Binding(get: { model.autoSettleOnMerge }, set: { value in Task { await model.setAutoSettleOnMerge(value) } })
                    )
                    SettingsSymbolToggle(
                        symbol: "clock",
                        label: "Auto-settle inactive threads",
                        isOn: Binding(
                            get: { model.inactiveDays != nil },
                            set: { value in Task { await model.setInactiveThreads(value) } }
                        )
                    )
                    if let label = model.inactiveDaysLabel, let days = model.inactiveDays {
                        Stepper(value: Binding(
                            get: { days },
                            set: { value in Task { await model.setInactiveDays(value) } }
                        ), in: 1...90) {
                            HStack {
                                Text("Inactive days").font(.body)
                                Spacer()
                                Text(label).font(.body).foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                    }
                } header: {
                    Text("Auto-settle")
                }
                .disabled(model.hostControlsDisabled)
            }
            if model.showsAcrossEnvironments {
                Section {
                    SettingsAutoSettleMismatchRow(summary: model.mismatchSummary, disabled: model.hostControlsDisabled) {
                        Task { await model.applyAutoSettleDefaults() }
                    }
                } header: {
                    Text("Across environments")
                }
            }
            Section {
                SettingsSymbolToggle(symbol: "bolt.circle", label: "Working section", isOn: Binding(
                    get: { model.workingSection },
                    set: { model.workingSection = $0 }
                ))
            } header: {
                Text("Beta")
            } footer: {
                Text(model.workingFooter)
            }
            Section {
                ForEach(model.toolCallChoices) { choice in
                    SettingsMarkedChoiceRow(choice: choice) { model.selectToolCall(choice.id) }
                }
            } header: {
                Text("Beta: Tool calls in chat")
            } footer: {
                Text(model.toolCallFooter)
            }
            if model.showsPlanModeNote {
                Text("Build and Plan are available in thread settings when the selected engine supports Plan mode.")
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
    let summary: String
    var disabled = false
    let apply: () -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Auto-settle defaults differ").font(.body)
            Text(summary).font(.subheadline)
            Button("Apply auto-settle defaults", action: apply).disabled(disabled)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        // Text shares the row with the button: only the button acts (pass-12, RN runs only the pressed control).
        .buttonStyle(.settingsRowAction)
    }
}
