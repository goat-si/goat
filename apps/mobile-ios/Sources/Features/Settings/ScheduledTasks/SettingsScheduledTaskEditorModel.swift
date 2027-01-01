import Foundation
import Observation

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
    public private(set) var bots: [GoatScheduledTaskBot]
    public private(set) var conversations: [GoatScheduledTaskConversation]
    public private(set) var timeZone: String?
    public private(set) var mobileRoutineCrud: Bool?
    public private(set) var canWrite: Bool
    public private(set) var isEnvironmentDisconnected = false
    public private(set) var isSaving = false
    public private(set) var didSave = false
    public private(set) var isRotatingSecret = false
    public var showRotateSecretConfirmation = false
    /// Ephemeral one-time signing secret returned by a rotation (never persisted or logged; discarded on Done/close).
    public private(set) var webhookSecretOnce: String?
    public private(set) var secretAlreadyRevealed = false
    public var alertError: SettingsScheduledTaskAlertError?
    public var leaveGuardAlert: SettingsScheduledTaskLeaveGuardAlert?
    /// Dictation into the prompt (RN ScheduledTaskPromptField.tsx). Nil in tests that do not record.
    public let voice: VoiceInputViewModel?
    @ObservationIgnored private let dictationKey = UUID().uuidString

    @ObservationIgnored private let createTask: @MainActor (String, GoatScheduledTaskCreateInput) async throws -> GoatScheduledTask
    @ObservationIgnored private let updateTask: @MainActor (String, GoatScheduledTaskUpdateInput) async throws -> GoatScheduledTask
    @ObservationIgnored let rotateWebhookSecretCall: @MainActor (String, String) async throws -> GoatScheduledTaskWebhookRotationResult
    @ObservationIgnored private let loadTasks: (@MainActor (String) async throws -> GoatScheduledTasksResult)?
    @ObservationIgnored private let readRoutineCrud: (@MainActor (String) async throws -> Bool?)?
    @ObservationIgnored private let copyText: @MainActor (String) -> Bool
    @ObservationIgnored private let onDidMutate: (@MainActor (String) async -> Void)?
    @ObservationIgnored private var accessGeneration = 0
    @ObservationIgnored private var connectionGeneration = 0
    @ObservationIgnored private var connectedIDs: Set<String>?
    @ObservationIgnored private var lastObservedDigest: ScheduledTasksMachineDigest?
    @ObservationIgnored private var connectionRefreshTask: Task<Void, Never>?
    @ObservationIgnored private var connectionRefreshTaskID: UInt64 = 0
    @ObservationIgnored private var isRefreshingAccess = false
    @ObservationIgnored private var needsAccessRecovery = false
    @ObservationIgnored private var lastAccessErrorAt: Date?
    @ObservationIgnored var connectionDebounceNanoseconds: UInt64 = 250_000_000
    @ObservationIgnored var debounceWait: @MainActor (UInt64) async throws -> Void = { delay in
        if delay > 0 {
            try await Task.sleep(nanoseconds: delay)
        }
    }
    @ObservationIgnored var transientErrorRetryCooldownSeconds: TimeInterval = 2.0
    @ObservationIgnored var currentMachines: (@MainActor () -> [SettingsMachineRecord])?
    @ObservationIgnored private var saveQueued = false
    /// Who answers in the routine's thread or project, for the question before its prompt goes there.
    @ObservationIgnored var findAIProvider: (@MainActor (_ computerID: String, _ threadID: String?, _ projectID: String?) async -> ThreadAIProvider?)?

    private func isConnected(_ id: String) -> Bool {
        if let currentMachines { return currentMachines().contains { $0.id == id && $0.isOnline } }
        return connectedIDs?.contains(id) ?? true
    }
    @ObservationIgnored private var isPageActive = true
    @ObservationIgnored private var rotationGeneration = 0
    @ObservationIgnored private var rotationTask: Task<Void, Never>?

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
            loadTasks: { try await client.loadScheduledTasks(environmentID: $0) },
            readRoutineCrud: { try await client.readHostRoutineCrud(environmentID: $0) },
            copyText: copyText ?? { SystemReportCopier().copy($0) },
            onDidMutate: onDidMutate,
            voiceInput: ComposerDictationEngine.makeVoiceInput(client: client)
        )
        findAIProvider = { computer, thread, project in
            if let thread {
                return await ThreadAIProvider.find(
                    threadID: HostScopedThreadID.format(environmentID: computer, threadID: thread), computerID: computer, client: client
                )
            }
            guard let project else { return nil }
            return await ThreadAIProvider.ofProject(project, computerID: computer, client: client)
        }
    }

    init(
        session: SettingsScheduledTaskEditorSession,
        createTask: @escaping @MainActor (String, GoatScheduledTaskCreateInput) async throws -> GoatScheduledTask,
        updateTask: @escaping @MainActor (String, GoatScheduledTaskUpdateInput) async throws -> GoatScheduledTask,
        rotateWebhookSecret: @escaping @MainActor (String, String) async throws -> GoatScheduledTaskWebhookRotationResult,
        loadTasks: (@MainActor (String) async throws -> GoatScheduledTasksResult)? = nil,
        readRoutineCrud: (@MainActor (String) async throws -> Bool?)? = nil,
        copyText: @escaping @MainActor (String) -> Bool = { SystemReportCopier().copy($0) },
        onDidMutate: (@MainActor (String) async -> Void)? = nil,
        voiceInput: VoiceInputViewModel? = nil
    ) {
        self.voice = voiceInput
        self.baselineTask = session.task
        self.environmentLabel = session.environmentLabel
        self.availableEnvironments = session.availableEnvironments
        self.projects = session.projects
        self.bots = session.bots
        self.conversations = session.conversations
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
        self.loadTasks = loadTasks
        self.readRoutineCrud = readRoutineCrud
        self.copyText = copyText
        self.onDidMutate = onDidMutate
    }

    public var isEditing: Bool { baselineTask != nil }
    public var navigationTitle: String {
        isEditing ? SettingsRouteName.settingsScheduledTaskEdit.title : SettingsRouteName.settingsScheduledTaskNew.title
    }
    public var primaryButtonTitle: String {
        if isSaving { return GoatL10n.sourceText("Saving…") }
        return isEditing ? GoatL10n.sourceText("Save changes") : GoatL10n.sourceText("Create task")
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
            return (GoatL10n.sourceText("Webhook URL"), url, true)
        }
        if let path = webhook.path, !path.isEmpty {
            return (GoatL10n.sourceText("Webhook path"), path, false)
        }
        return nil
    }
    /// RN SettingsScheduledTasksRouteScreen.tsx:1080,1118-1128: GOAT 2 phones show Rotate signing secret only when signed.
    public var showsRotateSigningSecret: Bool { isWebhookReadOnly && isWebhookSignatureConfigured }
    public var canRotateSigningSecret: Bool {
        showsRotateSigningSecret && canManage && !isSaving && !environmentUnavailable && !isRotatingSecret
    }
    public var rotateSigningSecretLabel: String {
        isRotatingSecret ? GoatL10n.sourceText("Rotating…") : GoatL10n.string(.scheduledTasksRotateSigningSecret)
    }
    public var rotateConfirmationTitle: String { GoatL10n.string(.scheduledTasksRotateSigningSecretTitle) }
    public var rotateConfirmationMessage: String { GoatL10n.string(.scheduledTasksRotateSigningSecretDetail) }
    public var secretAlreadyRevealedNote: String { GoatL10n.string(.scheduledTasksRotateSigningSecretAlreadyRevealed) }
    public var environmentUnavailable: Bool {
        isEnvironmentDisconnected ||
            (!availableEnvironments.isEmpty && !availableEnvironments.contains { $0.id == draft.environmentID })
    }

    /// RN SettingsScheduledTasksRouteScreen.tsx:802-813: on GOAT 2, new/non-webhook tasks offer only
    /// At a time and Interval; an existing webhook routine locks to On webhook only.
    public var availableScheduleModes: [SettingsScheduledTaskScheduleMode] {
        isWebhookReadOnly ? [.webhook] : [.fixedTime, .interval]
    }

    public var availableNotificationPolicies: [GoatScheduledTaskNotificationPolicy] {
        var list: [GoatScheduledTaskNotificationPolicy] = [.allRuns, .failedRunsOnly]
        if draft.threadMode != .newThread || draft.notificationPolicy == GoatScheduledTaskNotificationPolicy.importantUpdates.rawValue {
            list.append(.importantUpdates)
        }
        return list
    }

    public var isKnownNotificationPolicy: Bool {
        GoatScheduledTaskNotificationPolicy(rawValue: draft.notificationPolicy) != nil
    }

    public var notificationPolicyLabel: String {
        switch GoatScheduledTaskNotificationPolicy(rawValue: draft.notificationPolicy) {
        case .allRuns: GoatL10n.sourceText("All runs")
        case .failedRunsOnly: GoatL10n.sourceText("Failed runs only")
        case .importantUpdates: GoatL10n.sourceText("Important updates")
        case nil: GoatL10n.sourceText("Unsupported policy (kept)")
        }
    }

    public var selectedProjectTitle: String {
        if let id = draft.projectID, let found = projects.first(where: { $0.id == id }) {
            return found.title
        }
        if isEditing, let id = draft.projectID, !id.isEmpty {
            return id
        }
        return projects.isEmpty ? GoatL10n.sourceText("No projects available") : GoatL10n.sourceText("Choose project")
    }

    public var hasScheduleChanges: Bool {
        !draft.scheduleMatches(initialDraft)
    }

    private var isPreservingLegacySubMinuteInterval: Bool {
        guard !hasScheduleChanges,
              draft.scheduleMode == .interval,
              case let .interval(ms)? = baselineTask?.schedule else { return false }
        return ms < 60_000
    }

    public var isIntervalInvalid: Bool {
        guard draft.scheduleMode == .interval, !isPreservingLegacySubMinuteInterval else { return false }
        return draft.buildSchedule() == nil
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
        isPageActive && !didSave && canManage && !isWebhookReadOnly && !isSaving && !isDictating
            && !environmentUnavailable && isConnected(draft.environmentID)
    }

    // MARK: - Prompt dictation

    /// Recording or transcribing: the prompt is locked and the task cannot be saved until the transcript arrives.
    public var isDictating: Bool { voice?.state.blocksSubmission == true }
    public var isPromptLocked: Bool { isSaving || isWebhookReadOnly || isDictating }
    /// The mic shows only when something can transcribe.
    public var showsDictation: Bool { !isWebhookReadOnly && (isDictating || voice?.isAvailable == true) }

    /// The caret is always at the end, so a transcript is added after the prompt. The machine is part of the key: a
    /// transcript never lands in a draft for another machine.
    private var promptSnapshot: VoiceDraftSnapshot {
        VoiceDraftSnapshot(
            ownerKey: "scheduled-task:\(dictationKey):\(draft.environmentID)", text: draft.prompt,
            selectionStart: draft.prompt.count, selectionEnd: draft.prompt.count, revision: 0
        )
    }

    public func startDictation() async {
        guard showsDictation, !isSaving, isPageActive else { return }
        await voice?.start(
            draftSnapshot: promptSnapshot, readDraft: { [weak self] in self?.promptSnapshot },
            onCommit: { [weak self] text, _ in self?.draft.prompt = text }
        )
    }

    public func finishDictation() async { _ = await voice?.stopAndTranscribe() }

    public func cancelDictation() {
        guard isDictating, let voice else { return }
        Task { await voice.cancel() }
    }

    public func selectEnvironment(_ id: String) {
        guard !isEnvironmentLocked, !isSaving, id != draft.environmentID,
              let target = availableEnvironments.first(where: { $0.id == id }) else { return }
        cancelDictation()
        connectionGeneration += 1
        accessGeneration += 1
        connectionRefreshTask?.cancel()
        connectionRefreshTask = nil
        connectionRefreshTaskID &+= 1
        lastObservedDigest = nil
        needsAccessRecovery = false
        lastAccessErrorAt = nil
        mobileRoutineCrud = nil
        canWrite = false
        isEnvironmentDisconnected = !isConnected(id)
        draft.environmentID = target.id
        environmentLabel = target.label
        projects = target.projects
        timeZone = target.timeZone
        bots = target.bots
        conversations = target.conversations
        selectBot(nil)
        selectThreadMode(.newThread)
        draft.projectID = target.projects.first?.id
    }

    /// Synchronously applies a disconnect that happened before or during editor initialization so an immediate
    /// `.task` access refresh cannot mark an offline environment connected.
    public func syncInitialDisconnectIfNeeded(_ machines: [SettingsMachineRecord]) {
        connectedIDs = Set(machines.filter(\.isOnline).map(\.id))
        let envID = draft.environmentID
        let current = machines.first(where: { $0.id == envID })
        lastObservedDigest = current.map(ScheduledTasksMachineDigest.init)
        guard let current, current.isOnline else {
            handleDisconnect(environmentID: envID)
            return
        }
    }

    /// Re-reads `host_status.mobileRoutineCrud` and `settings:write` for the active environment with a generation
    /// guard so an older refresh never overwrites a newer one or a disconnect (RN `hostRoutineCrud.ts:65-70,87-105`).
    public func refreshAccess() async {
        await refreshAccess(allowingReconnectFor: nil)
    }

    /// Retries access refresh after a transient RPC failure while the environment remains online.
    public func retryAccessRefresh() async {
        let envID = draft.environmentID
        guard isConnected(envID) else { return }
        if isEnvironmentDisconnected {
            guard needsAccessRecovery else { return }
            await handleConnectionChange(environmentID: envID, isConnected: true)
        } else {
            await refreshAccess()
        }
    }

    private func refreshAccess(allowingReconnectFor reconnectGeneration: Int?) async {
        guard loadTasks != nil || readRoutineCrud != nil else { return }
        if !isConnected(draft.environmentID) || (reconnectGeneration == nil && isEnvironmentDisconnected) {
            return
        }
        accessGeneration += 1
        isRefreshingAccess = true
        canWrite = false
        mobileRoutineCrud = nil
        let generation = accessGeneration
        let expectedConnectionGeneration = reconnectGeneration ?? connectionGeneration
        let envID = draft.environmentID
        defer {
            if accessGeneration == generation {
                isRefreshingAccess = false
            }
        }
        func isCurrent() -> Bool {
            isConnected(envID) && !Task.isCancelled && accessGeneration == generation
                && connectionGeneration == expectedConnectionGeneration
                && draft.environmentID == envID
                && (reconnectGeneration != nil || !isEnvironmentDisconnected)
        }
        do {
            let loaded = try await loadTasks?(envID)
            guard isCurrent() else { return }
            let hostFlag: Bool?
            if let readRoutineCrud {
                hostFlag = (try? await readRoutineCrud(envID)) ?? nil
                guard isCurrent() else { return }
            } else {
                hostFlag = nil
            }
            mobileRoutineCrud = ScheduledTaskCapability.resolveMobileRoutineCrud(
                hostFlag: hostFlag,
                loadedFlag: loaded?.mobileRoutineCrud
            )
            if let loaded {
                canWrite = loaded.canWrite
                if !loaded.projects.isEmpty {
                    projects = loaded.projects
                }
                timeZone = loaded.timeZone
                if !loaded.bots.isEmpty { bots = loaded.bots }
                if !loaded.conversations.isEmpty { conversations = loaded.conversations }
            }
            needsAccessRecovery = false
            lastAccessErrorAt = nil
            if reconnectGeneration != nil {
                isEnvironmentDisconnected = false
            }
            if !canRotateSigningSecret {
                showRotateSecretConfirmation = false
            }
        } catch is CancellationError {
            return
        } catch {
            guard isCurrent() else { return }
            // Fail closed on transient RPC error WITHOUT setting `isEnvironmentDisconnected = true`,
            // so the editor never locks out permanently and can recover on retry or next sync.
            mobileRoutineCrud = nil
            canWrite = false
            showRotateSecretConfirmation = false
            needsAccessRecovery = true
            lastAccessErrorAt = Date()
        }
    }

    public func handleDisconnect(environmentID: String) {
        guard environmentID == draft.environmentID else { return }
        connectionRefreshTask?.cancel()
        connectionRefreshTask = nil
        connectionRefreshTaskID &+= 1
        connectionGeneration += 1
        accessGeneration += 1
        isEnvironmentDisconnected = true
        needsAccessRecovery = false
        lastAccessErrorAt = nil
        mobileRoutineCrud = nil
        canWrite = false
        showRotateSecretConfirmation = false
    }

    public func handleConnectionChange(environmentID: String, isConnected: Bool) async {
        guard environmentID == draft.environmentID else { return }
        guard isConnected else {
            handleDisconnect(environmentID: environmentID)
            return
        }
        connectionGeneration += 1
        let reconnectGeneration = connectionGeneration
        accessGeneration += 1
        mobileRoutineCrud = nil
        canWrite = false
        showRotateSecretConfirmation = false
        await refreshAccess(allowingReconnectFor: reconnectGeneration)
    }

    /// Reconciles live machine updates for the active environment without locking out the editor on
    /// unchanged 80 ms `.goatLiveWorkspaceDidChange` churn (`IOS-P0-1`). Only real disconnects fail
    /// closed immediately; online metadata/capability changes and reconnect/transient-error recovery
    /// use a starvation-free single-flight debounced refresh.
    func connectionChanged(_ machines: [SettingsMachineRecord]) {
        let envID = draft.environmentID
        connectedIDs = Set(machines.filter(\.isOnline).map(\.id))
        let current = machines.first(where: { $0.id == envID })
        let digest = current.map(ScheduledTasksMachineDigest.init)
        guard let current, let digest, digest.isOnline else {
            lastObservedDigest = digest
            if !isEnvironmentDisconnected {
                handleDisconnect(environmentID: envID)
            }
            return
        }
        if !current.label.isEmpty {
            environmentLabel = current.label
        }
        let previous = lastObservedDigest
        lastObservedDigest = digest
        let digestChanged = (previous != nil && previous != digest)
        let recoveringFromDisconnect = isEnvironmentDisconnected
        let recoveringFromTransientError: Bool = {
            guard needsAccessRecovery, !isRefreshingAccess else { return false }
            guard let failedAt = lastAccessErrorAt else { return true }
            return Date().timeIntervalSince(failedAt) >= transientErrorRetryCooldownSeconds
        }()
        let needsInitialBootstrap = (previous == nil && mobileRoutineCrud == nil && !isRefreshingAccess)
        guard digestChanged || recoveringFromDisconnect || recoveringFromTransientError || needsInitialBootstrap else {
            return
        }
        // Single-flight & starvation guard: if a refresh for this exact online digest is already
        // debouncing or in flight (including reconnect or transient-error recovery), never cancel it
        // or reset the debounce timer on unchanged 80 ms workspace churn ticks.
        if !digestChanged && (isRefreshingAccess || connectionRefreshTask != nil) {
            return
        }
        connectionRefreshTask?.cancel()
        connectionRefreshTaskID &+= 1
        let taskID = connectionRefreshTaskID
        let delay = connectionDebounceNanoseconds
        let wait = debounceWait
        let expectedConnectionGeneration = connectionGeneration
        connectionRefreshTask = Task { [weak self] in
            defer {
                if let self, self.connectionRefreshTaskID == taskID {
                    self.connectionRefreshTask = nil
                }
            }
            if delay > 0 {
                do {
                    try await wait(delay)
                } catch {
                    return
                }
            }
            guard !Task.isCancelled, let self,
                  self.connectionRefreshTaskID == taskID,
                  self.connectionGeneration == expectedConnectionGeneration,
                  self.draft.environmentID == envID else {
                return
            }
            await self.syncConnectionStates(machines)
        }
    }

    func waitForPendingConnectionRefreshForTesting() async {
        while let task = connectionRefreshTask {
            await task.value
        }
    }

    public func syncConnectionStates(_ machines: [SettingsMachineRecord]) async {
        let envID = draft.environmentID
        connectedIDs = Set(machines.filter(\.isOnline).map(\.id))
        let current = machines.first(where: { $0.id == envID })
        lastObservedDigest = current.map(ScheduledTasksMachineDigest.init)
        if let current {
            if !current.isOnline {
                handleDisconnect(environmentID: envID)
            } else {
                if !current.label.isEmpty {
                    environmentLabel = current.label
                }
                if loadTasks != nil || readRoutineCrud != nil {
                    await handleConnectionChange(environmentID: envID, isConnected: true)
                }
            }
        } else {
            handleDisconnect(environmentID: envID)
        }
    }

    public func selectProject(_ id: String) {
        guard !isProjectLocked else { return }
        draft.projectID = id
        // A conversation belongs to its project.
        if !projectConversations.contains(where: { $0.id == draft.conversationID }) { draft.conversationID = nil }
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

    /// An alert that closes late does not take away the one that replaced it.
    public func setLeaveGuard(_ alert: SettingsScheduledTaskLeaveGuardAlert, isShown: Bool) {
        if isShown { leaveGuardAlert = alert } else if leaveGuardAlert == alert { leaveGuardAlert = nil }
    }

    public func confirmDiscard(onDismiss: () -> Void) {
        leaveGuardAlert = nil
        handleDisappear()
        onDismiss()
    }

    public func handleAppear() {
        isPageActive = true
    }

    /// Cancels any in-flight signing-secret rotation and discards ephemeral secret state on page exit
    /// so a completion arriving after leave can never retain or store a plaintext secret.
    public func handleDisappear() {
        isPageActive = false
        cancelDictation()
        connectionRefreshTask?.cancel()
        connectionRefreshTask = nil
        connectionRefreshTaskID &+= 1
        rotationGeneration += 1
        rotationTask?.cancel()
        rotationTask = nil
        isRotatingSecret = false
        showRotateSecretConfirmation = false
        webhookSecretOnce = nil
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

    public func startRotateSigningSecret() {
        rotationTask?.cancel()
        rotationTask = Task { [weak self] in
            await self?.confirmRotateSigningSecret()
        }
    }

    /// RN SettingsScheduledTasksRouteScreen.tsx:1140-1171: executes only after user confirmation.
    public func confirmRotateSigningSecret() async {
        showRotateSecretConfirmation = false
        guard isPageActive, canRotateSigningSecret, let task = baselineTask else { return }
        rotationGeneration += 1
        let generation = rotationGeneration
        isRotatingSecret = true
        secretAlreadyRevealed = false
        defer {
            if rotationGeneration == generation {
                isRotatingSecret = false
                rotationTask = nil
            }
        }
        do {
            let result = try await rotateWebhookSecretCall(draft.environmentID, task.id)
            guard isPageActive, !Task.isCancelled, rotationGeneration == generation else {
                webhookSecretOnce = nil
                return
            }
            baselineTask = result.task
            if let once = result.webhookSecretOnce, !once.isEmpty {
                webhookSecretOnce = once
            } else if result.secretAlreadyRevealed {
                secretAlreadyRevealed = true
            }
            await onDidMutate?(draft.environmentID)
        } catch is CancellationError {
            return
        } catch {
            guard isPageActive, !Task.isCancelled, rotationGeneration == generation else { return }
            alertError = SettingsScheduledTaskAlertError(
                title: GoatL10n.string(.scheduledTasksRotateSigningSecretFailed),
                message: Self.formatRotationError(error)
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

    /// Reserve the tap before leaving the main actor. A different grant or target requires a new tap.
    @discardableResult
    func startSave(onSaved: @escaping @MainActor () -> Void) -> Task<Void, Never>? {
        guard canSubmit, !saveQueued else { return nil }
        let generation = accessGeneration
        let id = draft.environmentID
        saveQueued = true
        return Task {
            defer { saveQueued = false }
            guard generation == accessGeneration, id == draft.environmentID, !Task.isCancelled else { return }
            await save(onSaved: onSaved)
        }
    }

    /// Saves create or changed-fields-only edit (RN SettingsScheduledTasksRouteScreen.tsx:619-725,
    /// scheduledTasksMethods.ts:655-732).
    public func save(onSaved: () -> Void) async {
        guard canSubmit else { return }
        let trimmedTitle = draft.title.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedPrompt = draft.prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedSchedule: GoatScheduledTaskSchedule? = if let baseline = baselineTask, !hasScheduleChanges {
            baseline.schedule
        } else {
            draft.buildSchedule()
        }
        guard !trimmedTitle.isEmpty,
              !trimmedPrompt.isEmpty,
              let schedule = resolvedSchedule,
              isGoatBotRoutine || (draft.projectID?.isEmpty == false) else {
            alertError = SettingsScheduledTaskAlertError(
                title: GoatL10n.sourceText("Incomplete task"),
                message: GoatL10n.sourceText("Add a name, prompt, project, and valid schedule.")
            )
            return
        }
        let projectID = isGoatBotRoutine ? (baselineTask?.projectID ?? draft.projectID ?? "") : (draft.projectID ?? "")
        if !isEditing, !isGoatBotRoutine, !projects.isEmpty, !projects.contains(where: { $0.id == projectID }) {
            alertError = SettingsScheduledTaskAlertError(
                title: GoatL10n.sourceText("Project unavailable"),
                message: GoatL10n.sourceText("Choose a project in this environment.")
            )
            return
        }

        if needsConversation {
            alertError = SettingsScheduledTaskAlertError(
                title: SettingsScheduledTaskL10n.chooseConversation, message: SettingsScheduledTaskL10n.chooseConversationDetail
            )
            return
        }

        // The computer hands the prompt to its AI provider at every run.
        if trimmedPrompt != baselineTask?.prompt.trimmingCharacters(in: .whitespacesAndNewlines) {
            let asked = draft, gate = AIDataConsentGate.shared
            if gate.isRequired {
                guard await gate.confirm(aiDataRecipient(), in: aiDataScope), asked == draft, canSubmit else { return }
            }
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
                    notificationPolicy: sentPolicy,
                    freshSession: draft.threadMode == .freshSession
                )
                savedTask = try await updateTask(draft.environmentID, updateInput)
            } else {
                let createInput = GoatScheduledTaskCreateInput(
                    projectID: projectID,
                    title: trimmedTitle,
                    prompt: trimmedPrompt,
                    schedule: schedule,
                    enabled: draft.enabled,
                    notificationPolicy: sentPolicy,
                    boundThreadID: boundThreadID,
                    freshSession: draft.threadMode == .freshSession
                )
                savedTask = try await createTask(draft.environmentID, createInput)
            }
            if let sentPolicy, savedTask.notificationPolicy != sentPolicy {
                // The create already committed. Keep the requested policy dirty against the returned task.
                baselineTask = savedTask
                initialDraft = .edit(environmentID: draft.environmentID, task: savedTask)
                await onDidMutate?(draft.environmentID)
                alertError = SettingsScheduledTaskAlertError(
                    title: GoatL10n.sourceText("Unsupported environment"),
                    message: GoatL10n.sourceText("This environment did not save the notification policy. Update it and try again.")
                )
                return
            }
            didSave = true
            await onDidMutate?(draft.environmentID)
            onSaved()
        } catch {
            alertError = SettingsScheduledTaskAlertError(
                title: GoatL10n.sourceText("Could not save task"),
                message: error.localizedDescription
            )
        }
    }
}
