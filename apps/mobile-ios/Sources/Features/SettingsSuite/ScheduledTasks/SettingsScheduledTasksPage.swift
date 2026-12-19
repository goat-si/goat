import Combine
import SwiftUI

/// RN OperationalRoutinesSection.tsx:61-115, 147-274.
public struct SettingsScheduledTasksPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.scenePhase) private var scenePhase
    @Bindable var model: SettingsScheduledTasksModel
    @State private var now = Date()
    @State private var visible = false
    @State private var confirmation: PendingRun?
    private let clock = Timer.publish(every: 60, on: .main, in: .common).autoconnect()

    public init(model: SettingsScheduledTasksModel) { self.model = model }

    public var body: some View {
        List {
            if model.targets.isEmpty {
                Text(model.hasAvailableTargets
                     ? "No environments match these filters. Change the filter above."
                     : "Connect an environment to view and create scheduled tasks.")
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            ForEach(model.targets) { target in
                Section {
                    contents(target)
                } header: {
                    Label(target.label, systemImage: "desktopcomputer")
                } footer: {
                    Text("Create, edit, or delete routines on desktop.")
                }
            }
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        #endif
        .navigationTitle("Scheduled Tasks")
        // Neutral ink for buttons and switches, as the other Settings pages (RN ThemedSwitch, mobileTheme.ts:447).
        .tint(palette.primary.color)
        .task(id: model.targets) { for target in model.targets { await model.refresh(target) } }
        .onAppear { visible = true; now = Date() }
        .onDisappear { visible = false }
        .onReceive(clock) { if visible && scenePhase == .active { now = $0 } }
        .alert(confirmation?.title ?? "", isPresented: Binding(
            get: { confirmation != nil }, set: { if !$0 { confirmation = nil } }
        ), presenting: confirmation) { pending in
            Button(pending.confirm) { Task { await model.runNow(target: pending.target, task: pending.task) } }
            Button("Cancel", role: .cancel) { confirmation = nil }
        } message: { pending in Text(pending.message) }
    }

    @ViewBuilder private func contents(_ target: SettingsScheduledTasksTarget) -> some View {
        switch model.states[target.id] ?? .loading {
        case .loading:
            Text("Loading routines…")
        case let .failed(detail):
            VStack(alignment: .leading) {
                Text("Could not load routines.")
                Text(detail).font(.footnote)
                Button("Try again") { Task { await model.refresh(target) } }
            }.buttonStyle(.settingsRowAction)
        case let .loaded(result):
            let tasks = model.visibleTasks(target)
            if tasks.isEmpty {
                Text(target.projectIDs == nil ? "No routines on \(target.label) yet."
                     : "No routines in this project on \(target.label).")
            } else {
                ForEach(tasks) { task in row(task, target: target, result: result) }
            }
        }
    }

    private func row(_ task: GoatScheduledTask, target: SettingsScheduledTasksTarget, result: GoatScheduledTasksResult) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top) {
                VStack(alignment: .leading, spacing: 4) {
                    HStack { Text(task.title).font(.headline); Text(task.enabled ? "Active" : "Paused").font(.caption) }
                    Text(ScheduledTaskPresentation.summary(task: task, timeZone: result.timeZone, now: now))
                        .font(.subheadline)
                    Text("Runs on \(target.label)").font(.caption)
                    if let error = ScheduledTaskPresentation.run(task).error { Text("Run failed: \(error)").font(.footnote) }
                }
                Spacer()
                Toggle(task.enabled ? "Pause \(task.title)" : "Resume \(task.title)", isOn: Binding(
                    get: { task.enabled }, set: { value in Task { await model.setEnabled(value, target: target, task: task) } }
                )).labelsHidden().disabled(!result.canToggle || model.isToggling(target, task))
            }
            if task.schedule != .webhook {
                Button(model.isRunning(target, task) ? "Starting…" : "Run now") {
                    confirmation = PendingRun(target: target, task: task)
                }.accessibilityLabel("Run now \(task.title)")
                    .disabled(!result.canRunNow || model.isRunning(target, task))
            }
            if let error = model.actionError(target, task) { Text(error).font(.footnote) }
        }.buttonStyle(.settingsRowAction)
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
