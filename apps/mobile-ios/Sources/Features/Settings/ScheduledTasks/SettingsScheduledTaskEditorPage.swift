import SwiftUI

/// Native iOS inset-grouped editor for `SettingsScheduledTaskNew` and `SettingsScheduledTaskEdit` on GOAT 2 hosts.
/// RN truth: `SettingsScheduledTasksRouteScreen.tsx:367-1049`, `ScheduledTaskContextSections.tsx:107-153`,
/// `ScheduledTaskNotificationPolicySection.tsx:18-59`.
public struct SettingsScheduledTaskEditorPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable var model: SettingsScheduledTaskEditorModel
    private let onDismiss: (() -> Void)?

    public init(model: SettingsScheduledTaskEditorModel, onDismiss: (() -> Void)? = nil) {
        self.model = model
        self.onDismiss = onDismiss
    }

    public var body: some View {
        List {
            if model.environmentUnavailable {
                Section {
                    Text(GoatL10n.sourceText("This environment is disconnected. Reconnect before saving."))
                        .foregroundStyle(palette.danger.color)
                }
            }

            runsOnSection
            taskSection
            contextSection
            if model.showsDestination { SettingsScheduledTaskDestinationSection(model: model) }
            scheduleSection
            submitSection
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .navigationTitle(model.navigationTitle)
        .modifier(AIDataConsentPrompt(scope: model.aiDataScope))
        .tint(palette.primary.color)
        .task(id: model.draft.environmentID) { await model.refreshAccess() }
        .onAppear { model.handleAppear() }
        .onDisappear { model.handleDisappear() }
        .navigationBarBackButtonHidden(model.shouldPreventLeave)
        .interactiveDismissDisabled(model.shouldPreventLeave)
        .toolbar {
            if model.shouldPreventLeave {
                ToolbarItem(placement: .navigation) {
                    Button {
                        model.requestLeave { performDismiss() }
                    } label: {
                        Label(GoatL10n.sourceText("Back"), systemImage: "chevron.backward")
                    }
                    .accessibilityLabel(GoatL10n.sourceText("Back"))
                }
            }
        }
        .alert(model.alertError?.title ?? "", isPresented: Binding(
            get: { model.alertError != nil },
            set: { if !$0 { model.alertError = nil } }
        ), presenting: model.alertError) { _ in
            Button(GoatL10n.sourceText("OK"), role: .cancel) { model.alertError = nil }
        } message: { error in
            Text(error.message)
        }
        .alert(model.leaveGuardAlert?.title ?? "", isPresented: Binding(
            get: { model.leaveGuardAlert != nil },
            set: { if !$0 { model.cancelLeaveGuard() } }
        ), presenting: model.leaveGuardAlert) { guardKind in
            switch guardKind {
            case .saving:
                Button(GoatL10n.sourceText("OK"), role: .cancel) { model.cancelLeaveGuard() }
            case .discardChanges:
                Button(GoatL10n.sourceText("Keep editing"), role: .cancel) { model.cancelLeaveGuard() }
                Button(GoatL10n.sourceText("Discard changes"), role: .destructive) {
                    model.confirmDiscard { performDismiss() }
                }
            }
        } message: { guardKind in
            Text(guardKind.message)
        }
        .alert(model.rotateConfirmationTitle, isPresented: $model.showRotateSecretConfirmation) {
            Button(GoatL10n.sourceText("Rotate"), role: .destructive) {
                model.startRotateSigningSecret()
            }
            Button(GoatL10n.sourceText("Cancel"), role: .cancel) {
                model.cancelRotateSigningSecret()
            }
        } message: {
            Text(model.rotateConfirmationMessage)
        }
        .sheet(isPresented: Binding(
            get: { model.webhookSecretOnce != nil },
            set: { if !$0 { model.dismissWebhookSecret() } }
        )) {
            if let secret = model.webhookSecretOnce {
                WebhookSecretOnceSheet(
                    secret: secret,
                    onCopy: { model.copyWebhookSecret() },
                    onClose: { model.dismissWebhookSecret() }
                )
            }
        }
    }

    private func performDismiss() {
        if let onDismiss {
            onDismiss()
        } else {
            dismiss()
        }
    }

    private var runsOnSection: some View {
        Section {
            if model.isEnvironmentLocked || model.availableEnvironments.count <= 1 {
                HStack {
                    Text(GoatL10n.sourceText("Runs on"))
                    Spacer()
                    Label(model.environmentLabel, systemImage: "desktopcomputer")
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            } else {
                Picker(GoatL10n.sourceText("Runs on"), selection: Binding(
                    get: { model.draft.environmentID },
                    set: { model.selectEnvironment($0) }
                )) {
                    ForEach(model.availableEnvironments) { env in
                        Label(env.label, systemImage: "desktopcomputer").tag(env.id)
                    }
                }
                .disabled(model.isSaving)
            }
        }
    }

    private var taskSection: some View {
        Section(GoatL10n.sourceText("Task")) {
            TextField(GoatL10n.sourceText("Check for issues"), text: $model.draft.title)
                .disabled(model.isSaving || model.isWebhookReadOnly)
                .accessibilityLabel(GoatL10n.sourceText("Name"))
            TextField(GoatL10n.sourceText("Prompt"), text: $model.draft.prompt, axis: .vertical)
                .lineLimit(3...8)
                .disabled(model.isPromptLocked)
                .accessibilityLabel(GoatL10n.sourceText("Prompt"))
            if model.showsDictation, let voice = model.voice {
                HStack(spacing: 0) {
                    ComposerDictationStatusRow(voice: voice)
                    Spacer(minLength: 8)
                    ComposerDictationControl(
                        voice: voice,
                        onStart: { Task { await model.startDictation() } },
                        onConfirm: { Task { await model.finishDictation() } },
                        onCancel: { Task { await voice.cancel() } }
                    )
                }
                .disabled(model.isSaving)
                .listRowInsets(EdgeInsets(top: 0, leading: 20, bottom: 0, trailing: 8))
            }
        }
    }

    @ViewBuilder
    private var contextSection: some View {
        if model.isGoatBotRoutine {
            Section {
                HStack {
                    Text(GoatL10n.sourceText("Model"))
                    Spacer()
                    Text(GoatL10n.sourceText("GOAT Bot's model"))
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            } header: {
                Text("GOAT Bot")
            } footer: {
                Text(GoatL10n.sourceText("This routine sends its prompt to GOAT Bot. GOAT Bot answers with its own model settings, so a model chosen here would not be used."))
            }
        } else {
            Section {
                if model.isProjectLocked {
                    HStack {
                        Text(GoatL10n.sourceText("Project"))
                        Spacer()
                        Text(model.selectedProjectTitle)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                } else if model.projects.isEmpty {
                    HStack {
                        Text(GoatL10n.sourceText("Project"))
                        Spacer()
                        Text(GoatL10n.sourceText("No projects available"))
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                } else {
                    Picker(GoatL10n.sourceText("Project"), selection: Binding(
                        get: { model.draft.projectID ?? "" },
                        set: { model.selectProject($0) }
                    )) {
                        ForEach(model.projects) { project in
                            Text(project.title).tag(project.id)
                        }
                    }
                    .disabled(model.isSaving)
                }
            } header: {
                Text(GoatL10n.sourceText("Context"))
            } footer: {
                Text(model.fixedContextNote)
            }
        }
    }

    private var scheduleSection: some View {
        Section {
            Picker(GoatL10n.sourceText("Schedule"), selection: $model.draft.scheduleMode) {
                ForEach(model.availableScheduleModes, id: \.self) { mode in
                    Text(mode.label).tag(mode)
                }
            }
            .pickerStyle(.segmented)
            .disabled(model.isSaving || model.isWebhookReadOnly)

            switch model.draft.scheduleMode {
            case .fixedTime:
                fixedTimeRows
            case .interval:
                intervalRows
            case .webhook:
                SettingsScheduledTaskWebhookDetailsRows(model: model)
            }

            notificationPolicyRow

            Toggle(GoatL10n.sourceText("Enabled"), isOn: $model.draft.enabled)
                .accessibilityLabel(GoatL10n.sourceText("Task enabled"))
                .disabled(model.isSaving || model.isWebhookReadOnly)
        } header: {
            Text(GoatL10n.sourceText("Schedule"))
        } footer: {
            if model.draft.scheduleMode == .fixedTime {
                Text(GoatL10n.sourceText("Time uses the environment's time zone, which may differ from your phone's."))
            } else if model.isWebhookReadOnly {
                Text(model.webhookScheduleReadOnlyNote)
            }
        }
    }

    @ViewBuilder
    private var fixedTimeRows: some View {
        HStack {
            DatePicker(
                GoatL10n.sourceText("Time"),
                selection: timeOfDayBinding,
                displayedComponents: .hourAndMinute
            )
            .disabled(model.isSaving)
            if let zone = ScheduledTaskPresentation.timeZoneLabel(model.timeZone) {
                Text(zone)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }

        Menu {
            Button {
                model.selectEveryDay()
            } label: {
                if Set(model.draft.weekdays).count == 7 {
                    Label(GoatL10n.sourceText("Every day"), systemImage: "checkmark")
                } else {
                    Text(GoatL10n.sourceText("Every day"))
                }
            }
            Button {
                model.selectWeekdays()
            } label: {
                if Set(model.draft.weekdays) == Set([1, 2, 3, 4, 5]) {
                    Label(GoatL10n.sourceText("Weekdays"), systemImage: "checkmark")
                } else {
                    Text(GoatL10n.sourceText("Weekdays"))
                }
            }
            Divider()
            ForEach(ScheduledTaskPresentation.weekdayItems, id: \.index) { day in
                Button {
                    model.toggleWeekday(day.index)
                } label: {
                    if model.draft.weekdays.contains(day.index) {
                        Label(day.fullLabel, systemImage: "checkmark")
                    } else {
                        Text(day.fullLabel)
                    }
                }
            }
        } label: {
            HStack {
                Text(GoatL10n.sourceText("Repeat"))
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                Text(ScheduledTaskPresentation.repeatLabel(weekdays: model.draft.weekdays))
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .disabled(model.isSaving)
    }

    @ViewBuilder
    private var intervalRows: some View {
        HStack {
            Text(GoatL10n.sourceText("Minutes between runs"))
            Spacer()
            TextField("15", text: $model.draft.intervalMinutes)
                .multilineTextAlignment(.trailing)
                #if os(iOS)
                .keyboardType(.decimalPad)
                #endif
                .disabled(model.isSaving)
        }
        if model.isIntervalInvalid {
            Text(GoatL10n.sourceText("Intervals must be at least 1 minute. Update this interval before saving."))
                .font(.footnote)
                .foregroundStyle(palette.danger.color)
        } else if model.showsLegacySubMinuteIntervalNote {
            Text(GoatL10n.sourceText("This task previously ran more than once per minute. Saving requires an interval of at least 1 minute."))
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
        }
    }

    @ViewBuilder
    private var notificationPolicyRow: some View {
        Menu {
            ForEach(model.availableNotificationPolicies, id: \.self) { policy in
                Button {
                    model.draft.notificationPolicy = policy.rawValue
                } label: {
                    let label = policyLabel(policy)
                    if model.draft.notificationPolicy == policy.rawValue {
                        Label(label, systemImage: "checkmark")
                    } else {
                        Text(label)
                    }
                }
            }
        } label: {
            HStack {
                Text(GoatL10n.sourceText("Notifications"))
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                Text(model.notificationPolicyLabel)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .disabled(model.isSaving || model.isWebhookReadOnly)

        if !model.isKnownNotificationPolicy {
            Text(GoatL10n.sourceText("This environment uses a newer policy. It stays saved unless you choose another option."))
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
        }
    }

    private var submitSection: some View {
        Section {
            Button {
                model.startSave { performDismiss() }
            } label: {
                HStack {
                    Spacer()
                    if model.isSaving {
                        ProgressView()
                            .padding(.trailing, 6)
                    }
                    Text(model.primaryButtonTitle)
                        .fontWeight(.semibold)
                    Spacer()
                }
            }
            .disabled(!model.canSubmit)
        }
    }

    private func policyLabel(_ policy: GoatScheduledTaskNotificationPolicy) -> String {
        switch policy {
        case .allRuns: GoatL10n.sourceText("All runs")
        case .failedRunsOnly: GoatL10n.sourceText("Failed runs only")
        case .importantUpdates: GoatL10n.sourceText("Important updates")
        }
    }

    private var timeOfDayBinding: Binding<Date> {
        Binding(
            get: {
                let parts = model.draft.timeOfDay.split(separator: ":").compactMap { Int($0) }
                let hour = parts.count == 2 ? parts[0] : 9
                let minute = parts.count == 2 ? parts[1] : 0
                return Calendar.current.date(bySettingHour: hour, minute: minute, second: 0, of: Date()) ?? Date()
            },
            set: { date in
                let comps = Calendar.current.dateComponents([.hour, .minute], from: date)
                let h = comps.hour ?? 9
                let m = comps.minute ?? 0
                model.draft.timeOfDay = String(format: "%02d:%02d", h, m)
            }
        )
    }
}
