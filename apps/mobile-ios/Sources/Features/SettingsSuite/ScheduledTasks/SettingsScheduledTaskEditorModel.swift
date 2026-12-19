import Foundation
import Observation

public enum SettingsScheduledTaskScheduleMode: String, CaseIterable, Equatable, Hashable, Sendable {
    case fixedTime = "fixed_time"
    case interval = "interval"
    case webhook = "webhook"

    public var label: String {
        switch self {
        case .fixedTime: "At a time"
        case .interval: "Interval"
        case .webhook: "On webhook"
        }
    }
}

public enum SettingsScheduledTaskLeaveGuardAlert: Equatable {
    case saving
    case discardChanges

    public var title: String {
        switch self {
        case .saving: "Saving task"
        case .discardChanges: "Discard changes?"
        }
    }

    public var message: String {
        switch self {
        case .saving: "Wait for the task to finish saving before leaving."
        case .discardChanges: "Your unsaved changes will be lost."
        }
    }
}

public struct SettingsScheduledTaskEditorDraft: Equatable {
    public var environmentID: String
    public var title: String
    public var prompt: String
    public var projectID: String?
    public var scheduleMode: SettingsScheduledTaskScheduleMode
    public var timeOfDay: String
    public var weekdays: [Int]
    public var intervalMinutes: String
    public var notificationPolicy: String
    public var enabled: Bool

    public static func create(environmentID: String, projectID: String?) -> Self {
        Self(
            environmentID: environmentID,
            title: "",
            prompt: "",
            projectID: projectID,
            scheduleMode: .fixedTime,
            timeOfDay: "09:00",
            weekdays: [1, 2, 3, 4, 5],
            intervalMinutes: "15",
            notificationPolicy: GoatScheduledTaskNotificationPolicy.allRuns.rawValue,
            enabled: true
        )
    }

    public static func edit(environmentID: String, task: GoatScheduledTask) -> Self {
        let mode: SettingsScheduledTaskScheduleMode
        var timeOfDay = "09:00"
        var weekdays = [1, 2, 3, 4, 5]
        var intervalMinutes = "15"
        switch task.schedule {
        case let .fixedTime(time, days):
            mode = .fixedTime
            timeOfDay = time
            weekdays = (days?.isEmpty == false) ? Array(Set(days ?? [])).sorted() : [0, 1, 2, 3, 4, 5, 6]
        case let .interval(ms):
            mode = .interval
            let minutes = max(1.0, Double(ms) / 60_000.0)
            intervalMinutes = minutes.rounded() == minutes ? String(Int(minutes)) : String(minutes)
        case .webhook:
            mode = .webhook
        }
        return Self(
            environmentID: environmentID,
            title: task.title,
            prompt: task.prompt,
            projectID: task.projectID,
            scheduleMode: mode,
            timeOfDay: timeOfDay,
            weekdays: weekdays,
            intervalMinutes: intervalMinutes,
            notificationPolicy: task.notificationPolicy,
            enabled: task.enabled
        )
    }

    public func normalizedForDiff() -> Self {
        var copy = self
        copy.weekdays = Array(Set(weekdays)).sorted()
        return copy
    }

    public static func parseIntervalMinutes(_ value: String) -> Double {
        let cleaned = value.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: ",", with: ".")
        return Double(cleaned) ?? .nan
    }

    /// RN `scheduleFromDraft` (scheduledTaskDraft.ts:127-191).
    public func buildSchedule() -> GoatScheduledTaskSchedule? {
        switch scheduleMode {
        case .webhook:
            return .webhook
        case .interval:
            let minutes = Self.parseIntervalMinutes(intervalMinutes)
            guard minutes.isFinite, minutes >= 1 else { return nil }
            let everyMs = Int((minutes * 60_000.0).rounded())
            guard everyMs >= 60_000 else { return nil }
            return .interval(everyMilliseconds: everyMs)
        case .fixedTime:
            let sortedDays = Array(Set(weekdays)).sorted()
            guard !sortedDays.isEmpty,
                  sortedDays.allSatisfy({ (0...6).contains($0) }),
                  timeOfDay.range(of: #"^([01]?\d|2[0-3]):[0-5]\d$"#, options: .regularExpression) != nil else {
                return nil
            }
            return .fixedTime(timeOfDay: timeOfDay, weekdays: sortedDays.count == 7 ? nil : sortedDays)
        }
    }
}

/// ViewModel for `SettingsScheduledTaskNew` and `SettingsScheduledTaskEdit` on GOAT 2 hosts.
/// RN truth: `SettingsScheduledTasksRouteScreen.tsx:367-1049`, `ScheduledTaskContextSections.tsx:107-153`,
/// `ScheduledTaskNotificationPolicySection.tsx:18-59`, `scheduledTasksMethods.ts:655-732`.
@MainActor @Observable
public final class SettingsScheduledTaskEditorModel {
    public private(set) var baselineTask: GoatScheduledTask?
    public private(set) var initialDraft: SettingsScheduledTaskEditorDraft
    public var draft: SettingsScheduledTaskEditorDraft
    public private(set) var environmentLabel: String
    public private(set) var availableEnvironments: [SettingsScheduledTaskEditorEnvironment]
    public private(set) var projects: [GoatScheduledTaskProject]
    public private(set) var timeZone: String?
    public private(set) var mobileRoutineCrud: Bool?
    public private(set) var canWrite: Bool
    public private(set) var isSaving = false
    public private(set) var didSave = false
    public private(set) var isRotatingSecret = false
    public var showRotateSecretConfirmation = false
    /// Ephemeral one-time signing secret returned by a rotation (never persisted or logged; discarded on Done/close).
    public private(set) var webhookSecretOnce: String?
    public private(set) var secretAlreadyRevealed = false
    public var alertError: SettingsScheduledTaskAlertError?
    public var leaveGuardAlert: SettingsScheduledTaskLeaveGuardAlert?

    @ObservationIgnored private let createTask: @MainActor (String, GoatScheduledTaskCreateInput) async throws -> GoatScheduledTask
    @ObservationIgnored private let updateTask: @MainActor (String, GoatScheduledTaskUpdateInput) async throws -> GoatScheduledTask
    @ObservationIgnored let rotateWebhookSecretCall: @MainActor (String, String) async throws -> GoatScheduledTaskWebhookRotationResult
    @ObservationIgnored private let copyText: @MainActor (String) -> Bool
    @ObservationIgnored private let onDidMutate: (@MainActor (String) async -> Void)?

    public convenience init(
        session: SettingsScheduledTaskEditorSession,
        client: any GoatCoreClientProtocol,
        copyText: (@MainActor (String) -> Bool)? = nil,
        onDidMutate: (@MainActor (String) async -> Void)? = nil
    ) {
        self.init(
            session: session,
            createTask: { try await client.createScheduledTask(environmentID: $0, input: $1) },
            updateTask: { try await client.updateScheduledTask(environmentID: $0, input: $1) },
            rotateWebhookSecret: { try await client.rotateScheduledTaskWebhookSecret(environmentID: $0, taskID: $1) },
            copyText: copyText ?? { SystemReportCopier().copy($0) },
            onDidMutate: onDidMutate
        )
    }

    init(
        session: SettingsScheduledTaskEditorSession,
        createTask: @escaping @MainActor (String, GoatScheduledTaskCreateInput) async throws -> GoatScheduledTask,
        updateTask: @escaping @MainActor (String, GoatScheduledTaskUpdateInput) async throws -> GoatScheduledTask,
        rotateWebhookSecret: @escaping @MainActor (String, String) async throws -> GoatScheduledTaskWebhookRotationResult,
        copyText: @escaping @MainActor (String) -> Bool = { SystemReportCopier().copy($0) },
        onDidMutate: (@MainActor (String) async -> Void)? = nil
    ) {
        self.baselineTask = session.task
        self.environmentLabel = session.environmentLabel
        self.availableEnvironments = session.availableEnvironments
        self.projects = session.projects
        self.timeZone = session.timeZone
        self.mobileRoutineCrud = session.mobileRoutineCrud
        self.canWrite = session.canWrite
        let startDraft: SettingsScheduledTaskEditorDraft
        if let task = session.task {
            startDraft = .edit(environmentID: session.environmentID, task: task)
        } else {
            startDraft = .create(environmentID: session.environmentID, projectID: session.projects.first?.id)
        }
        self.initialDraft = startDraft
        self.draft = startDraft
        self.createTask = createTask
        self.updateTask = updateTask
        self.rotateWebhookSecretCall = rotateWebhookSecret
        self.copyText = copyText
        self.onDidMutate = onDidMutate
    }

    public var isEditing: Bool { baselineTask != nil }
    public var navigationTitle: String {
        isEditing ? SettingsRouteName.settingsScheduledTaskEdit.title : SettingsRouteName.settingsScheduledTaskNew.title
    }
    public var primaryButtonTitle: String {
        if isSaving { return "Saving…" }
        return isEditing ? "Save changes" : "Create task"
    }
    public var canManage: Bool { mobileRoutineCrud == true && canWrite }
    public var isWebhookReadOnly: Bool { baselineTask?.schedule == .webhook }
    public var isEnvironmentLocked: Bool { isEditing }
    public var isProjectLocked: Bool { isEditing }
    public var isGoatBotRoutine: Bool { baselineTask?.goatBotRoutine == true }
    public var fixedContextNote: String { GoatL10n.string(.scheduledTasksFixedContextNote) }
    public var webhookScheduleReadOnlyNote: String { GoatL10n.string(.scheduledTasksWebhookScheduleReadOnly) }
    public var isWebhookSignatureConfigured: Bool { baselineTask?.webhook?.signatureConfigured == true }
    public var webhookAddressDisplay: (label: String, address: String, copyable: Bool)? {
        guard let webhook = baselineTask?.webhook else { return nil }
        if let url = webhook.url, !url.isEmpty {
            return ("Webhook URL", url, true)
        }
        if let path = webhook.path, !path.isEmpty {
            return ("Webhook path", path, false)
        }
        return nil
    }
    /// RN SettingsScheduledTasksRouteScreen.tsx:1080,1118-1128: GOAT 2 phones show Rotate signing secret only when signed.
    public var showsRotateSigningSecret: Bool { isWebhookReadOnly && isWebhookSignatureConfigured }
    public var canRotateSigningSecret: Bool {
        showsRotateSigningSecret && canManage && !isSaving && !environmentUnavailable && !isRotatingSecret
    }
    public var rotateSigningSecretLabel: String {
        isRotatingSecret ? "Rotating…" : GoatL10n.string(.scheduledTasksRotateSigningSecret)
    }
    public var rotateConfirmationTitle: String { GoatL10n.string(.scheduledTasksRotateSigningSecretTitle) }
    public var rotateConfirmationMessage: String { GoatL10n.string(.scheduledTasksRotateSigningSecretDetail) }
    public var secretAlreadyRevealedNote: String { GoatL10n.string(.scheduledTasksRotateSigningSecretAlreadyRevealed) }
    public var environmentUnavailable: Bool {
        !availableEnvironments.isEmpty && !availableEnvironments.contains { $0.id == draft.environmentID }
    }

    /// RN SettingsScheduledTasksRouteScreen.tsx:802-813: on GOAT 2, new/non-webhook tasks offer only
    /// At a time and Interval; an existing webhook routine locks to On webhook only.
    public var availableScheduleModes: [SettingsScheduledTaskScheduleMode] {
        isWebhookReadOnly ? [.webhook] : [.fixedTime, .interval]
    }

    public var availableNotificationPolicies: [GoatScheduledTaskNotificationPolicy] {
        var list: [GoatScheduledTaskNotificationPolicy] = [.allRuns, .failedRunsOnly]
        if baselineTask?.threadID != nil || draft.notificationPolicy == GoatScheduledTaskNotificationPolicy.importantUpdates.rawValue {
            list.append(.importantUpdates)
        }
        return list
    }

    public var isKnownNotificationPolicy: Bool {
        GoatScheduledTaskNotificationPolicy(rawValue: draft.notificationPolicy) != nil
    }

    public var notificationPolicyLabel: String {
        switch GoatScheduledTaskNotificationPolicy(rawValue: draft.notificationPolicy) {
        case .allRuns: "All runs"
        case .failedRunsOnly: "Failed runs only"
        case .importantUpdates: "Important updates"
        case nil: "Unsupported policy (kept)"
        }
    }

    public var selectedProjectTitle: String {
        if let id = draft.projectID, let found = projects.first(where: { $0.id == id }) {
            return found.title
        }
        if isEditing, let id = draft.projectID, !id.isEmpty {
            return id
        }
        return projects.isEmpty ? "No projects available" : "Choose project"
    }

    public var isIntervalInvalid: Bool {
        guard draft.scheduleMode == .interval else { return false }
        let minutes = SettingsScheduledTaskEditorDraft.parseIntervalMinutes(draft.intervalMinutes)
        return !(minutes.isFinite && minutes >= 1)
    }

    public var showsLegacySubMinuteIntervalNote: Bool {
        guard draft.scheduleMode == .interval, !isIntervalInvalid,
              case let .interval(ms)? = baselineTask?.schedule else { return false }
        return ms < 60_000
    }

    public var hasChanges: Bool {
        draft.normalizedForDiff() != initialDraft.normalizedForDiff()
    }

    public var shouldPreventLeave: Bool {
        (hasChanges || isSaving) && !didSave
    }

    public var canSubmit: Bool {
        canManage && !isWebhookReadOnly && !isSaving && !environmentUnavailable
    }

    public func selectEnvironment(_ id: String) {
        guard !isEnvironmentLocked,
              let target = availableEnvironments.first(where: { $0.id == id }) else { return }
        draft.environmentID = target.id
        environmentLabel = target.label
        projects = target.projects
        timeZone = target.timeZone
        draft.projectID = target.projects.first?.id
    }

    public func selectProject(_ id: String) {
        guard !isProjectLocked else { return }
        draft.projectID = id
    }

    public func selectEveryDay() {
        draft.weekdays = [0, 1, 2, 3, 4, 5, 6]
    }

    public func selectWeekdays() {
        draft.weekdays = [1, 2, 3, 4, 5]
    }

    public func toggleWeekday(_ day: Int) {
        if draft.weekdays.contains(day) {
            draft.weekdays.removeAll { $0 == day }
        } else {
            draft.weekdays.append(day)
            draft.weekdays.sort()
        }
    }

    public func requestLeave(onDismiss: () -> Void) {
        if didSave || !shouldPreventLeave {
            onDismiss()
            return
        }
        leaveGuardAlert = isSaving ? .saving : .discardChanges
    }

    public func cancelLeaveGuard() {
        leaveGuardAlert = nil
    }

    public func confirmDiscard(onDismiss: () -> Void) {
        leaveGuardAlert = nil
        onDismiss()
    }

    public func copyWebhookAddress() {
        guard let address = webhookAddressDisplay, address.copyable else { return }
        _ = copyText(address.address)
    }

    public func requestRotateSigningSecret() {
        guard canRotateSigningSecret else { return }
        showRotateSecretConfirmation = true
    }

    public func cancelRotateSigningSecret() {
        showRotateSecretConfirmation = false
    }

    /// RN SettingsScheduledTasksRouteScreen.tsx:1140-1171: executes only after user confirmation.
    public func confirmRotateSigningSecret() async {
        showRotateSecretConfirmation = false
        guard canRotateSigningSecret, let task = baselineTask else { return }
        isRotatingSecret = true
        secretAlreadyRevealed = false
        defer { isRotatingSecret = false }
        do {
            let result = try await rotateWebhookSecretCall(draft.environmentID, task.id)
            baselineTask = result.task
            if let once = result.webhookSecretOnce, !once.isEmpty {
                webhookSecretOnce = once
            } else if result.secretAlreadyRevealed {
                secretAlreadyRevealed = true
            }
            await onDidMutate?(draft.environmentID)
        } catch {
            alertError = SettingsScheduledTaskAlertError(
                title: GoatL10n.string(.scheduledTasksRotateSigningSecretFailed),
                message: error.localizedDescription
            )
        }
    }

    public func copyWebhookSecret() {
        guard let secret = webhookSecretOnce else { return }
        _ = copyText(secret)
    }

    /// Discards the ephemeral signing secret immediately (RN WebhookSecretOnceSheet.tsx:9-37, :1195).
    public func dismissWebhookSecret() {
        webhookSecretOnce = nil
    }

    /// Saves create or changed-fields-only edit (RN SettingsScheduledTasksRouteScreen.tsx:619-725,
    /// scheduledTasksMethods.ts:655-732).
    public func save(onSaved: () -> Void) async {
        guard canSubmit else { return }
        let trimmedTitle = draft.title.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedPrompt = draft.prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTitle.isEmpty,
              !trimmedPrompt.isEmpty,
              let schedule = draft.buildSchedule(),
              isGoatBotRoutine || (draft.projectID?.isEmpty == false) else {
            alertError = SettingsScheduledTaskAlertError(
                title: "Incomplete task",
                message: "Add a name, prompt, project, and valid schedule."
            )
            return
        }
        let projectID = isGoatBotRoutine ? (baselineTask?.projectID ?? draft.projectID ?? "") : (draft.projectID ?? "")
        if !isEditing, !isGoatBotRoutine, !projects.isEmpty, !projects.contains(where: { $0.id == projectID }) {
            alertError = SettingsScheduledTaskAlertError(
                title: "Project unavailable",
                message: "Choose a project in this environment."
            )
            return
        }

        let sentPolicy: String? = isKnownNotificationPolicy ? draft.notificationPolicy : nil
        isSaving = true
        defer { isSaving = false }
        do {
            let savedTask: GoatScheduledTask
            if let baseline = baselineTask {
                let updateInput = GoatScheduledTaskUpdateInput.changedFields(
                    from: baseline,
                    title: trimmedTitle,
                    prompt: trimmedPrompt,
                    schedule: schedule,
                    enabled: draft.enabled,
                    notificationPolicy: sentPolicy
                )
                savedTask = try await updateTask(draft.environmentID, updateInput)
            } else {
                let createInput = GoatScheduledTaskCreateInput(
                    projectID: projectID,
                    title: trimmedTitle,
                    prompt: trimmedPrompt,
                    schedule: schedule,
                    enabled: draft.enabled,
                    notificationPolicy: sentPolicy
                )
                savedTask = try await createTask(draft.environmentID, createInput)
            }
            if let sentPolicy, savedTask.notificationPolicy != sentPolicy {
                alertError = SettingsScheduledTaskAlertError(
                    title: "Unsupported environment",
                    message: "This environment did not save the notification policy. Update it and try again."
                )
                return
            }
            didSave = true
            await onDidMutate?(draft.environmentID)
            onSaved()
        } catch {
            alertError = SettingsScheduledTaskAlertError(
                title: "Could not save task",
                message: error.localizedDescription
            )
        }
    }
}
