import Foundation

extension PreviewGoatCoreClient {
    // MARK: - Thread Detail & Composer

    public func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        try checkForcedError()
        return try lock.withLock {
            if let machineID, !snapshot.machines.contains(where: { $0.id == machineID }) {
                throw GoatCoreError.environmentOffline(environmentID: machineID)
            }
            // A side chat the demo started opens like any thread; its prompt is its first message (P10T1-01).
            // Agent child threads open from the Agents sheet (PreviewGoatCoreClient+ThreadAgents.swift).
            let allThreads = snapshot.threads + page2Threads + Array(sideChatChildByParentID.values) + agentChildren.all
            guard let summary = allThreads.first(where: { $0.id == threadID }) else {
                throw GoatCoreError.rpcFailure(message: "This thread was not found.")
            }
            if let machineID, summary.machineID != machineID {
                throw GoatCoreError.rpcFailure(message: "This thread is on another machine.")
            }
            let config = composerConfigByThreadID[threadID] ?? ComposerConfiguration(
                modelID: "claude-opus-4-6",
                modelLabel: "Claude Opus 4.6",
                effort: .high
            )
            let outbox = outboxEntriesByID.values
                .filter { $0.threadID == threadID }
                .sorted { $0.id < $1.id }
            return ThreadDetailSnapshot(
                summary: summary,
                messages: messagesByThreadID[threadID] ?? [],
                activeModelLabel: config.modelLabel,
                composerConfig: config,
                availableModels: PreviewGoatCoreFixtures.sampleModels,
                autocompleteItems: [],
                outboxEntries: outbox,
                isStreamingActive: streamingActiveByThreadID[threadID] ?? false,
                isMachineOffline: simulateOfflineForThreadIDsUnsafe.contains(threadID),
                runState: previewRunState(threadID: threadID),
                connection: simulateOfflineForThreadIDsUnsafe.contains(threadID)
                    ? ComposerConnectionState(
                        phase: .offline,
                        machineLabel: snapshot.machines.first(where: { $0.id == summary.machineID })?.name,
                        snapshotCapturedAt: previewSnapshotCapturedAt
                    )
                    : .connected,
                attachmentCapabilities: ComposerAttachmentCapabilities(
                    fileAttachments: true,
                    attachmentUploads: true,
                    maxUploadBytes: 50 * 1024 * 1024
                ),
                providerSlashCommands: PreviewGoatCoreFixtures.sampleProviderSlashCommands,
                sideChatAllowed: demoMode == nil && !sideChatDisallowedThreadIDs.contains(threadID)
                    && !sideChatChildByParentID.values.contains { $0.id == threadID },
                feed: demoMode.map { $0.feed(threadID, messagesByThreadID[threadID] ?? []) }
                    ?? PreviewGoatCoreFixtures.sampleThreadFeed(threadID: threadID, messages: messagesByThreadID[threadID] ?? [])
            )
        }
    }

    public func sendMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?
    ) async throws -> ThreadMessageItem {
        try checkForcedError()
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !attachments.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Message cannot be empty")
        }
        return try lock.withLock {
            if simulateOfflineForThreadIDsUnsafe.contains(threadID) {
                throw GoatCoreError.environmentOffline(environmentID: snapshot.activeMachine?.name ?? "host")
            }
            if let configuration {
                composerConfigByThreadID[threadID] = configuration
            }
            let message = ThreadMessageItem(
                id: "msg-\(UUID().uuidString.prefix(8))",
                role: .user,
                authorLabel: "You",
                body: trimmed,
                timestampLabel: "",
                isStreaming: false,
                createdAt: Date(),
                updatedAt: Date(),
                attachments: attachments.map(ThreadMessageAttachment.init(onPhone:))
            )
            messagesByThreadID[threadID, default: []].append(message)
            if let demoMode { messagesByThreadID[threadID, default: []].append(demoMode.reply(after: message)) }
            return message
        }
    }

    public func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot {
        try checkForcedError()
        lock.withLock {
            // RN interrupts with holdQueue: the stopped run is "interrupted", so Resume thread shows next.
            if streamingActiveByThreadID[threadID] == true {
                resumableThreadIDs.insert(threadID)
            }
            streamingActiveByThreadID[threadID] = false
            if var list = messagesByThreadID[threadID], let last = list.last, last.isStreaming {
                list[list.count - 1] = last.replacing(isStreaming: false)
                messagesByThreadID[threadID] = list
            }
        }
        return try await loadThreadDetail(threadID: threadID)
    }

    public func dispatchMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?,
        dispatchMode: ComposerDispatchMode,
        clientRequestID: String
    ) async throws -> ComposerDispatchResult {
        let result = try await dispatchMessage(
            threadID: threadID, text: text, attachments: attachments, configuration: configuration, dispatchMode: dispatchMode
        )
        // The thread's own copy names the send, as the host's log does.
        lock.withLock {
            guard let index = messagesByThreadID[threadID]?.lastIndex(where: { $0.id == result.message.id }) else { return }
            messagesByThreadID[threadID]?[index].clientRequestID = clientRequestID
        }
        return result
    }

    public func dispatchMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?,
        dispatchMode: ComposerDispatchMode
    ) async throws -> ComposerDispatchResult {
        lock.withLock { recordedDispatchModes.append(dispatchMode) }
        let message = try await sendMessage(
            threadID: threadID,
            text: text,
            attachments: attachments,
            configuration: configuration
        )
        let runState = lock.withLock { () -> ComposerRunState in
            switch dispatchMode {
            case .queue where streamingActiveByThreadID[threadID] == true:
                queueCountByThreadID[threadID, default: 0] += 1
            // Demo Mode has already answered, so no run stays open.
            case .auto where streamingActiveByThreadID[threadID] != true && demoMode == nil:
                streamingActiveByThreadID[threadID] = true
                resumableThreadIDs.remove(threadID)
            default:
                break
            }
            return previewRunState(threadID: threadID)
        }
        return ComposerDispatchResult(message: message, runState: runState)
    }

    /// RN `resumeThread` (`resume-thread.ts:70-108`): release a held queue, else continue the interrupted run
    /// with "Continue where you left off.".
    public func resumeThread(threadID: String) async throws -> ThreadDetailSnapshot {
        try checkForcedError()
        lock.withLock {
            if (queueCountByThreadID[threadID] ?? 0) > 0 {
                queueCountByThreadID[threadID] = 0
            } else {
                messagesByThreadID[threadID, default: []].append(
                    ThreadMessageItem(
                        id: "msg-\(UUID().uuidString.prefix(8))",
                        role: .user,
                        authorLabel: "You",
                        body: "Continue where you left off.",
                        timestampLabel: "",
                        isStreaming: false,
                        createdAt: Date(),
                        updatedAt: Date()
                    )
                )
            }
            resumableThreadIDs.remove(threadID)
            streamingActiveByThreadID[threadID] = true
        }
        return try await loadThreadDetail(threadID: threadID)
    }

    public func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary {
        try checkForcedError()
        return try lock.withLock {
            let allThreads = snapshot.threads + page2Threads
            guard let parent = allThreads.first(where: { $0.id == threadID }) else {
                throw GoatCoreError.rpcFailure(message: "This thread was not found.")
            }
            recordedSideChatPrompts.append(prompt)
            let child = sideChatChildByParentID[threadID] ?? PreviewThreadRecord(
                environmentID: parent.machineID, threadID: "\(threadID)-side", projectID: parent.projectID,
                title: "Side chat: \(parent.title)", status: .working, updatedAtMs: PreviewGoatCoreFixtures.agoMs(0)
            ).summary(projects: PreviewGoatCoreFixtures.sampleProjects, machines: snapshot.machines)
            sideChatChildByParentID[threadID] = child
            if !prompt.isEmpty {
                // The phone formats the time from the dates (RN renderMessageEntry.tsx:80); no worded time.
                let now = Date()
                messagesByThreadID[child.id, default: []].append(
                    ThreadMessageItem(
                        id: "msg-\(UUID().uuidString.prefix(8))",
                        role: .user,
                        authorLabel: "You",
                        body: prompt,
                        timestampLabel: "",
                        isStreaming: false,
                        createdAt: now,
                        updatedAt: now
                    )
                )
            }
            return child
        }
    }

    /// Caller holds `lock`.
    func previewRunState(threadID: String) -> ComposerRunState {
        let queued = queueCountByThreadID[threadID] ?? 0
        if streamingActiveByThreadID[threadID] == true {
            return ComposerRunState(phase: .running, canSteer: true, canStop: true, queueCount: queued)
        }
        return ComposerRunState(
            phase: .idle,
            canResume: resumableThreadIDs.contains(threadID) || queued > 0,
            queueCount: queued
        )
    }


    public func updateComposerConfiguration(
        threadID: String,
        configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration {
        try checkForcedError()
        return lock.withLock {
            composerConfigByThreadID[threadID] = configuration
            return configuration
        }
    }

    public func queueOutboxMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem]
    ) async throws -> OutboxMessageEntry {
        try checkForcedError()
        let entry = OutboxMessageEntry(
            id: "outbox-\(UUID().uuidString.prefix(8))",
            threadID: threadID,
            text: text,
            attachments: attachments,
            createdAt: Date(),
            waitReason: .offline,
            status: .queued
        )
        lock.withLock {
            outboxEntriesByID[entry.id] = entry
        }
        return entry
    }

    public func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem {
        try checkForcedError()
        if let sent = try await retryPendingNewThreadCreation(entryID: entryID) {
            return sent
        }
        let entry = try lock.withLock { () -> OutboxMessageEntry in
            guard !inFlightOutboxRetryIDs.contains(entryID) else {
                throw GoatCoreError.rpcFailure(message: "Outbox item \(entryID) is already being retried.")
            }
            guard let found = outboxEntriesByID[entryID] else {
                throw GoatCoreError.rpcFailure(message: "Outbox item \(entryID) not found")
            }
            if simulateOfflineForThreadIDsUnsafe.contains(found.threadID) {
                throw GoatCoreError.environmentOffline(environmentID: snapshot.activeMachine?.name ?? "host")
            }
            inFlightOutboxRetryIDs.insert(entryID)
            return found
        }
        defer {
            lock.withLock {
                _ = inFlightOutboxRetryIDs.remove(entryID)
            }
        }
        let sent = try await sendMessage(
            threadID: entry.threadID,
            text: entry.text,
            attachments: entry.attachments,
            configuration: nil
        )
        lock.withLock {
            _ = outboxEntriesByID.removeValue(forKey: entryID)
        }
        return sent
    }

    public func cancelOutboxMessage(entryID: String) async throws {
        try checkForcedError()
        if try cancelPendingNewThreadCreation(entryID: entryID) {
            return
        }
        try lock.withLock {
            guard !inFlightOutboxRetryIDs.contains(entryID) else {
                throw GoatCoreError.rpcFailure(message: "Cannot cancel outbox item \(entryID) while retry is in flight.")
            }
            _ = outboxEntriesByID.removeValue(forKey: entryID)
        }
    }

    // MARK: - Library & Settings

    public func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot {
        try checkForcedError()
        return lock.withLock {
            let route = snapshot.activeMachine.map { "\($0.name) via \($0.routeKind.rawValue)" } ?? "No active host"
            let diagnostics = DiagnosticsSnapshot(
                appVersion: "1.0.0",
                buildNumber: "1",
                flavorLabel: identity.penChannel == .dev ? "Dev" : "Native Preview",
                penChannelLabel: identity.penChannel.rawValue.uppercased(),
                bundleIdentifier: identity.bundleIdentifier,
                activeRouteSummary: route,
                sqliteSuspensionSummary: "WAL quiesce 1500ms · NO_CKPT_ON_CLOSE=1 · mmap=0"
            )
            return LibrarySettingsSnapshot(
                notificationPrivacy: notificationPrivacy,
                appearance: appearancePreference,
                storage: storageBreakdown,
                diagnostics: diagnostics
            )
        }
    }

    public func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode {
        try checkForcedError()
        return lock.withLock {
            notificationPrivacy = mode
            return notificationPrivacy
        }
    }

    public func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference {
        try checkForcedError()
        return lock.withLock {
            appearancePreference = preference
            return appearancePreference
        }
    }

    public func clearVolatileCache() async throws -> StorageCacheBreakdown {
        try checkForcedError()
        return lock.withLock {
            storageBreakdown = StorageCacheBreakdown(
                volatileRenderCacheBytes: 0,
                volatileMediaThumbnailBytes: 0,
                volatileOfflineThreadsBytes: 0,
                durableMetadataCount: storageBreakdown.durableMetadataCount,
                pairedMachineCredentialsCount: storageBreakdown.pairedMachineCredentialsCount,
                lastClearedLabel: "Cleared just now"
            )
            return storageBreakdown
        }
    }

    // MARK: - Internal Helpers

    func checkForcedError() throws {
        if let err = forcedError {
            throw err
        }
    }

    func filterThreads(_ items: [ThreadSummary], by query: ThreadSearchQuery) -> [ThreadSummary] {
        items.filter { thread in
            if !query.includeArchived && thread.isArchived { return false }
            if query.ownedAgentsOnly && !thread.isOwnedAgent { return false }
            if let machineID = query.machineID, !machineID.isEmpty, thread.machineID != machineID { return false }
            if let runStates = query.runStates, !runStates.isEmpty, !runStates.contains(thread.runState) { return false }
            if let runState = query.runState, thread.runState != runState { return false }
            let needle = query.query.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !needle.isEmpty else { return true }
            return thread.title.localizedCaseInsensitiveContains(needle)
                || thread.projectName.localizedCaseInsensitiveContains(needle)
                || thread.previewText.localizedCaseInsensitiveContains(needle)
                || thread.machineName.localizedCaseInsensitiveContains(needle)
        }
    }

    func updateThread(
        id: String,
        transform: (ThreadSummary) -> ThreadSummary
    ) throws -> ThreadSummary {
        try lock.withLock {
            if let idx = snapshot.threads.firstIndex(where: { $0.id == id }) {
                let updated = transform(snapshot.threads[idx])
                var threads = snapshot.threads
                threads[idx] = updated
                snapshot = copySnapshot(threads: threads)
                return updated
            }
            if let idx = page2Threads.firstIndex(where: { $0.id == id }) {
                let updated = transform(page2Threads[idx])
                page2Threads[idx] = updated
                return updated
            }
            throw GoatCoreError.rpcFailure(message: "This thread was not found.")
        }
    }

    func markInlineApprovalResolved(decisionID: String, label: String) {
        updateDemoThreadStatus()
        for (threadID, list) in messagesByThreadID {
            messagesByThreadID[threadID] = list.map { msg in
                guard let approval = msg.inlineApproval, approval.decisionID == decisionID else { return msg }
                return msg.replacing(
                    inlineApproval: ThreadInlineApprovalCard(
                        decisionID: approval.decisionID,
                        title: approval.title,
                        summary: approval.summary,
                        requiresBiometricApproval: approval.requiresBiometricApproval,
                        resolutionLabel: label,
                        options: approval.options,
                        canRespond: approval.canRespond
                    )
                )
            }
        }
    }

    func markInlineAskAnswered(decisionID: String, answer: String) {
        updateDemoThreadStatus()
        for (threadID, list) in messagesByThreadID {
            messagesByThreadID[threadID] = list.map { msg in
                guard let ask = msg.askRequest, ask.decisionID == decisionID else { return msg }
                return msg.replacing(askRequest: ask.answered(answer))
            }
        }
    }

    func parsePairing(
        _ input: PairingMethodInput
    ) throws -> (slug: String, name: String, route: ConnectionRouteKind, hostAddress: String) {
        switch input {
        case .qrPayload(let raw):
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard trimmed.contains("://") else {
                throw GoatCoreError.invalidPairingInput(reason: "Scanned QR code did not contain a valid GOAT pairing URL.")
            }
            let sanitized = Self.sanitizedDisplayAddress(from: trimmed)
            let route: ConnectionRouteKind = sanitized.contains("100.")
                ? .tailscaleDirect
                : (sanitized.contains("192.168.") || sanitized.contains(".local") ? .directLAN : .penRelay)
            return ("qr-\(trimmed.count)", "Paired via QR", route, sanitized)
        case .pairingURI(let uri):
            let trimmed = uri.trimmingCharacters(in: .whitespacesAndNewlines)
            guard trimmed.contains("://") else {
                throw GoatCoreError.invalidPairingInput(reason: "Enter a valid pairing link (e.g. goat2-native://pair/...).")
            }
            let sanitized = Self.sanitizedDisplayAddress(from: trimmed)
            let route: ConnectionRouteKind = sanitized.contains("tailscale") || sanitized.contains("100.")
                ? .tailscaleDirect
                : (sanitized.contains("192.168.") || sanitized.contains(".local") ? .directLAN : .penRelay)
            return ("link-\(trimmed.count)", "Paired via Link", route, sanitized)
        case .manualCode(let code):
            let trimmed = code.trimmingCharacters(in: .whitespacesAndNewlines)
            guard trimmed.count >= 6 else {
                throw GoatCoreError.invalidPairingInput(reason: "Pairing code must be at least 6 characters.")
            }
            return ("code-\(trimmed.prefix(4).lowercased())", "Paired via Code", .penRelay, "relay.pen.goat.si")
        }
    }

    /// Extracts a ticket-free `host[:port]` display label so pairing secrets in query/fragment never persist or display.
    static func sanitizedDisplayAddress(from rawURI: String) -> String {
        guard let components = URLComponents(string: rawURI) else {
            return "relay.pen.goat.si"
        }
        if let queryHost = components.queryItems?.first(where: { $0.name == "host" })?.value,
           !queryHost.isEmpty {
            let cleaned = queryHost
                .components(separatedBy: CharacterSet(charactersIn: "?#"))
                .first?
                .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            if !cleaned.isEmpty {
                return cleaned
            }
        }
        if let host = components.host, !host.isEmpty, host != "pair" {
            if let port = components.port {
                return "\(host):\(port)"
            }
            return host
        }
        return "relay.pen.goat.si"
    }

    func copySnapshot(
        activeMachine: MachineSummary?? = nil,
        machines: [MachineSummary]? = nil,
        bots: [BotRosterItem]? = nil,
        threads: [ThreadSummary]? = nil,
        inboxItems: [InboxDecisionItem]? = nil
    ) -> WorkspaceSnapshot {
        WorkspaceSnapshot(
            accountInitials: snapshot.accountInitials,
            activeMachine: activeMachine ?? snapshot.activeMachine,
            machines: machines ?? snapshot.machines,
            bots: bots ?? snapshot.bots,
            threads: threads ?? snapshot.threads,
            inboxItems: inboxItems ?? snapshot.inboxItems,
            librarySections: snapshot.librarySections,
            hasMoreThreads: snapshot.hasMoreThreads,
            nextThreadsCursor: snapshot.nextThreadsCursor
        )
    }

    public func loadHostNotificationSettings(environmentID: String) async throws -> HostNotificationSettingsSnapshot {
        HostNotificationSettingsSnapshot(settings: hostNotifications.read(), canWrite: true)
    }
    public func updateHostNotificationSettings(environmentID: String, settings: HostNotificationSettings) async throws -> HostNotificationSettings {
        hostNotifications.write(settings)
    }

    public func loadKeptItemOutput(threadID: String, itemID: String) async throws -> String {
        try checkForcedError()
        guard threadID == "thr-ios-scaffold", itemID == "turn-artifact-1" else {
            throw GoatCoreError.rpcFailure(message: "Kept item not found.")
        }
        return #"{"status":"ok","value":{"artifact":{"artifactId":"art_suspensionplan","title":"Suspension cutover plan","latestVersion":2}}}"#
    }

    public func loadThreadServerSettings(environmentID: String) async throws -> SettingsThreadServerSettings {
        threadSettings.read(environmentID)
    }
    public func updateThreadServerSettings(environmentID: String, patch: SettingsThreadServerSettingsPatch) async throws {
        threadSettings.apply(patch, to: environmentID)
    }
}

/// Preview fixtures for the computer's notification settings (keeper demo walks); never a live fallback.
final class PreviewHostNotificationsBacking: @unchecked Sendable {
    private let lock = NSLock()
    private var settings: HostNotificationSettings = {
        var settings = HostNotificationSettings(agentScope: .allAgents)
        settings.quietHours = HostQuietHours(enabled: true, start: "22:00", end: "08:00", timezone: "Asia/Seoul")
        return settings
    }()
    func read() -> HostNotificationSettings { lock.withLock { settings } }
    func write(_ next: HostNotificationSettings) -> HostNotificationSettings { lock.withLock { settings = next; return next } }
}

/// Preview fixtures for the computers' thread settings (keeper demo walks); never a live fallback.
final class PreviewThreadSettingsBacking: @unchecked Sendable {
    private let lock = NSLock()
    private var byEnvironment: [String: SettingsThreadServerSettings] = [:]
    private static let initial = SettingsThreadServerSettings(autoResumeLimitedThreads: false, snoozeLimitedThreads: false,
                                                              autoSettleOnMerge: true, autoSettleAfterDays: 7, canWrite: true)
    func read(_ id: String) -> SettingsThreadServerSettings { lock.withLock { byEnvironment[id] ?? Self.initial } }
    func apply(_ patch: SettingsThreadServerSettingsPatch, to id: String) {
        lock.withLock { byEnvironment[id] = patch.applied(to: byEnvironment[id] ?? Self.initial) }
    }
}
