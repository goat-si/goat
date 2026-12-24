import Combine
import SwiftUI

/// RN SettingsScheduledTasksRouteScreen.tsx:210-363,1202-1405 and OperationalRoutinesSection.tsx:61-115,147-274.
public struct SettingsScheduledTasksPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsScheduledTasksModel
    @State private var now = Date()
    @State private var visible = false
    @State private var confirmation: PendingRun?
    private let clock = Timer.publish(every: 60, on: .main, in: .common).autoconnect()

    public init(model: SettingsScheduledTasksModel) { self.model = model }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        List {
            if model.targets.isEmpty {
                Text(model.hasAvailableTargets
                     ? GoatL10n.sourceText("No environments match these filters. Change the filter above.")
                     : GoatL10n.sourceText("Connect an environment to view and create scheduled tasks."))
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            ForEach(model.targets) { target in
                Section {
                    contents(target)
                } header: {
                    Label(target.label, systemImage: "desktopcomputer")
                } footer: {
                    if let footer = model.sectionFooter(target) {
                        Text(footer)
                    }
                }
            }
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        #endif
        .navigationTitle(SettingsRouteName.settingsScheduledTasks.localizedTitle(locale: effectiveLocale))
        // Neutral ink for buttons and switches, as the other Settings pages (RN ThemedSwitch, mobileTheme.ts:447).
        .tint(palette.primary.color)
        .toolbar {
            if model.canCreate {
                ToolbarItem(placement: .primaryAction) {
                    Button {
                        model.startNewTask()
                    } label: {
                        Image(systemName: "plus")
                    }
                    .accessibilityLabel(GoatL10n.sourceText("New task"))
                }
            }
        }
        .task(id: model.targets) { await model.refreshAll(model.targets) }
        .onAppear { visible = true; now = Date() }
        .onDisappear { visible = false }
        .onReceive(clock) { if visible && scenePhase == .active { now = $0 } }
        .alert(confirmation?.title ?? "", isPresented: Binding(
            get: { confirmation != nil }, set: { if !$0 { confirmation = nil } }
        ), presenting: confirmation) { pending in
            Button(pending.confirm) { Task { await model.runNow(target: pending.target, task: pending.task) } }
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) { confirmation = nil }
        } message: { pending in Text(pending.message) }
        .alert(model.pendingDelete?.title ?? "", isPresented: Binding(
            get: { model.pendingDelete != nil }, set: { if !$0 { model.cancelDelete() } }
        ), presenting: model.pendingDelete) { pending in
            Button(pending.confirmLabel, role: .destructive) { model.startDelete(pending) }
            Button(pending.cancelLabel, role: .cancel) { model.cancelDelete() }
        } message: { pending in Text(pending.message) }
        .alert(model.alertError?.title ?? "", isPresented: Binding(
            get: { model.alertError != nil }, set: { if !$0 { model.alertError = nil } }
        ), presenting: model.alertError) { _ in
            Button(GoatL10n.sourceText("OK"), role: .cancel) { model.alertError = nil }
        } message: { error in Text(error.message) }
    }

    @ViewBuilder private func contents(_ target: SettingsScheduledTasksTarget) -> some View {
        switch model.states[target.id] ?? .loading {
        case .loading:
            Text(GoatL10n.string(.commonLoading, locale: effectiveLocale) + "…")
                .goatFont(.body)
                .foregroundStyle(palette.foregroundMuted.color)
        case let .failed(detail):
            VStack(alignment: .leading, spacing: 4) {
                Text(GoatL10n.string(.fleetLoadTasksFailed, locale: effectiveLocale))
                    .goatFont(.body)
                Text(detail).goatFont(.caption).foregroundStyle(palette.foregroundMuted.color)
                Button(GoatL10n.string(.actionRetry, locale: effectiveLocale)) { Task { await model.refresh(target) } }
            }.buttonStyle(.settingsRowAction)
        case let .loaded(result):
            let tasks = model.visibleTasks(target)
            if model.isCrudMode(target) {
                if tasks.isEmpty {
                    Text(target.projectIDs == nil ? GoatL10n.sourceText("No scheduled tasks yet.") : GoatL10n.sourceText("No tasks in this project."))
                        .foregroundStyle(palette.foregroundMuted.color)
                } else {
                    ForEach(tasks) { task in
                        SettingsScheduledTaskCrudRow(
                            model: model,
                            task: task,
                            target: target,
                            result: result,
                            now: now
                        )
                    }
                }
            } else {
                if tasks.isEmpty {
                    Text(target.projectIDs == nil ? GoatL10n.sourceText("No routines on \(target.label) yet.")
                         : GoatL10n.sourceText("No routines in this project on \(target.label)."))
                        .foregroundStyle(palette.foregroundMuted.color)
                } else {
                    ForEach(tasks) { task in operationalRow(task, target: target, result: result) }
                }
            }
        }
    }

    private func operationalRow(
        _ task: GoatScheduledTask,
        target: SettingsScheduledTasksTarget,
        result: GoatScheduledTasksResult
    ) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top) {
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text(task.title).font(.headline)
                        Text(task.enabled ? GoatL10n.sourceText("Active") : GoatL10n.sourceText("Paused"))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    Text(ScheduledTaskPresentation.summary(task: task, timeZone: result.timeZone, now: now))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text(GoatL10n.sourceText("Runs on \(target.label)"))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    if let error = ScheduledTaskPresentation.run(task).error {
                        Text(GoatL10n.sourceText("Run failed: \(error)"))
                            .font(.footnote)
                            .foregroundStyle(palette.danger.color)
                    }
                }
                Spacer()
                Toggle(task.enabled ? GoatL10n.sourceText("Pause \(task.title)") : GoatL10n.sourceText("Resume \(task.title)"), isOn: Binding(
                    get: { task.enabled }, set: { value in Task { await model.setEnabled(value, target: target, task: task) } }
                )).labelsHidden().disabled(!result.canToggle || model.isToggling(target, task))
            }
            HStack(spacing: 20) {
                if task.canStartNow {
                    Button(model.isRunning(target, task) ? GoatL10n.sourceText("Starting…") : GoatL10n.sourceText("Run now")) {
                        confirmation = PendingRun(target: target, task: task)
                    }.accessibilityLabel(GoatL10n.sourceText("Run now \(task.title)"))
                        .disabled(!result.canRunNow || model.isRunning(target, task))
                }
                if let thread = model.lastRunThread(target: target, task: task) {
                    SettingsScheduledTaskLastRunButton(thread: thread)
                }
            }
            if let error = model.actionError(target, task) {
                Text(error).font(.footnote).foregroundStyle(palette.danger.color)
            }
        }.buttonStyle(.settingsRowAction)
    }
}

/// Opens the thread of the last run in the app navigator. Without one there is nowhere to go, so the action stays out.
private struct SettingsScheduledTaskLastRunButton: View {
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    let thread: GoatThreadRef

    var body: some View {
        if let navigator {
            Button(SettingsScheduledTaskL10n.openLastRun) {
                navigator.openThreadPreservingBotOrigin(.thread(.existing(thread)))
            }
        }
    }
}

private struct PendingRun {
    let target: SettingsScheduledTasksTarget
    let task: GoatScheduledTask
    var copy: ScheduledTaskPresentation.Confirmation { ScheduledTaskPresentation.confirmation(title: task.title, machine: target.label) }
    var title: String { copy.title }
    var message: String { copy.message }
    var confirm: String { copy.confirm }
}

/// RN EnvironmentTasks row (`SettingsScheduledTasksRouteScreen.tsx:1311-1401`).
/// The row-text Edit button uses `.buttonStyle(.settingsRowAction)` and the overflow Menu uses
/// `.menuStyle(.button)` + `.buttonStyle(.borderless)` (as `ThreadListSectionViews.swift:85-86`), so
/// SwiftUI `List` keeps their hit areas separate and a tap on row text opens Edit only.
struct SettingsScheduledTaskCrudRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsScheduledTasksModel
    let task: GoatScheduledTask
    let target: SettingsScheduledTasksTarget
    let result: GoatScheduledTasksResult
    let now: Date

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var canEdit: Bool { model.canEdit(target, task) }
    private var canDelete: Bool { model.canDelete(target, task) }
    private var isAppEvent: Bool { task.appEvent != nil }

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            Button {
                model.startEditTask(target: target, task: task)
            } label: {
                VStack(alignment: .leading, spacing: 4) {
                    Text(task.title)
                        .font(.headline)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Text(ScheduledTaskPresentation.crudSummary(task: task, timeZone: result.timeZone, now: now))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(2)
                    if let error = ScheduledTaskPresentation.run(task).error {
                        Text(GoatL10n.sourceText("Run: \(error)"))
                            .font(.subheadline)
                            .foregroundStyle(palette.danger.color)
                            .lineLimit(2)
                    }
                    if isAppEvent {
                        Text(SettingsScheduledTaskL10n.appEventReadOnly)
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .multilineTextAlignment(.leading)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .buttonStyle(.settingsRowAction)
            .disabled(!canEdit)
            .accessibilityLabel(isAppEvent ? task.title : GoatL10n.sourceText("Edit \(task.title)"))

            Menu {
                menuItems
            } label: {
                Image(systemName: "ellipsis")
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 44, height: 44)
                    .contentShape(Rectangle())
            }
            .menuStyle(.button)
            .buttonStyle(.borderless)
            .accessibilityLabel(GoatL10n.sourceText("Actions for \(task.title)"))
        }
    }

    @ViewBuilder private var menuItems: some View {
        if !isAppEvent {
            Button(GoatL10n.string(.actionEdit, locale: effectiveLocale)) {
                model.startEditTask(target: target, task: task)
            }
            .disabled(!canEdit)
        }

        Button(task.enabled ? GoatL10n.string(.fleetPause, locale: effectiveLocale) : GoatL10n.string(.fleetResume, locale: effectiveLocale)) {
            Task { await model.setEnabled(!task.enabled, target: target, task: task) }
        }
        .disabled(!result.canToggle || model.isToggling(target, task))

        if task.canStartNow {
            Button(GoatL10n.string(.fleetRunNow, locale: effectiveLocale)) {
                Task { await model.runNow(target: target, task: task) }
            }
            .disabled(!result.canRunNow || model.isRunning(target, task))
        }

        if let thread = model.lastRunThread(target: target, task: task) {
            SettingsScheduledTaskLastRunButton(thread: thread)
        }

        if !isAppEvent {
            Button(GoatL10n.string(.actionDelete, locale: effectiveLocale), role: .destructive) {
                model.requestDelete(target: target, task: task)
            }
            .disabled(!canDelete || model.isDeleting(target, task))
        }
    }
}
