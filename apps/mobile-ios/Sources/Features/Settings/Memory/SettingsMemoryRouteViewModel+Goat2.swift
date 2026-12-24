import Foundation

/// GOAT 2 V2 live snapshot, settings feed, and action builders for SettingsMemoryRouteViewModel.
/// RN truth: origin/goat2 apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:314-475
/// and useGoat2MemorySettings.ts:62-114.
extension SettingsMemoryRouteViewModel {
    func startGoat2Flow(environmentID: String, generation gen: Int) async {
        do {
            let stream = try await client.subscribeMemoryStatus(environmentID: environmentID)
            try Task.checkCancellation()
            await withCheckedContinuation { continuation in
                updatesTask = Task { [weak self] in
                    var responded = false
                    do {
                        for try await status in stream {
                            guard !Task.isCancelled, let self, gen == self.connectionGeneration else { break }
                            try await self.refresh(environmentID: environmentID, status: status, generation: gen)
                            guard gen == self.connectionGeneration else { break }
                            self.state = .connected
                            await self.syncV2()
                            if !responded {
                                responded = true
                                self.startSettingsFeed(environmentID: environmentID, generation: gen)
                                continuation.resume()
                            }
                        }
                        if !responded {
                            if !Task.isCancelled {
                                self?.errorMessage = GoatL10n.sourceText("Memory status ended before the host responded.")
                                self?.state = .failure
                            }
                            continuation.resume()
                        }
                    } catch {
                        if !Task.isCancelled {
                            self?.errorMessage = error.localizedDescription
                            if self?.snapshot == nil { self?.state = .failure }
                            await self?.syncV2()
                        }
                        if !responded { continuation.resume() }
                    }
                }
            }
        } catch is CancellationError {
            state = .loading
        } catch {
            errorMessage = error.localizedDescription
            state = .failure
        }
    }

    func startSettingsFeed(environmentID: String, generation: Int) {
        settingsTask?.cancel()
        dreamProvidersTask?.cancel()
        dreamProvidersTask = Task { [weak self] in
            guard let self else { return }
            do {
                let providers = try await self.client.loadMemoryDreamProviders(environmentID: environmentID)
                guard !Task.isCancelled, generation == self.connectionGeneration else { return }
                self.dreamProviders = providers.map {
                    SettingsMemoryV2DreamProviderItem(instanceID: $0.instanceId, name: $0.name, canAuthorize: $0.canAuthorize)
                }
                await self.syncV2()
            } catch {
                guard !Task.isCancelled, generation == self.connectionGeneration else { return }
                self.dreamProviders = nil
                await self.syncV2()
            }
        }

        settingsTask = Task { [weak self] in
            guard let self else { return }
            var received = false
            do {
                let settingsStream = try await self.client.subscribeMemorySettings(environmentID: environmentID)
                for try await value in settingsStream {
                    guard !Task.isCancelled, generation == self.connectionGeneration else { break }
                    received = true
                    self.liveSettingsState = value
                    self.settingsFeedFailed = false
                    await self.syncV2()
                }
                if !received, !Task.isCancelled, generation == self.connectionGeneration {
                    self.settingsFeedFailed = true
                    await self.syncV2()
                }
            } catch {
                if !Task.isCancelled, generation == self.connectionGeneration {
                    self.settingsFeedFailed = true
                    await self.syncV2()
                }
            }
        }
    }

    func fetchExternalSources(environmentID: String) async -> GoatCoreMemoryExternalSources? {
        try? await client.loadMemoryExternalSources(environmentID: environmentID)
    }

    func refresh(environmentID: String, status: GoatCoreMemoryLiveStatus, generation: Int? = nil) async throws {
        let expectedGen = generation ?? connectionGeneration
        async let filesTask = client.listMemoryFiles(environmentID: environmentID, includeConflicts: true)
        async let runsTask = client.listMemoryHistoryRuns(environmentID: environmentID, limit: 100)
        async let promptTask = client.loadMemoryEffectivePrompt(environmentID: environmentID)
        async let externalTask = fetchExternalSources(environmentID: environmentID)
        let files = try await filesTask
        let runs = try await runsTask
        let prompt = try await promptTask
        let external = await externalTask
        try Task.checkCancellation()
        guard expectedGen == connectionGeneration else { return }
        liveStatus = status
        snapshot = GoatCoreMemorySnapshot(status: nil, files: files, available: true)
        baseV2Snapshot = SettingsMemoryV2Builder.buildSnapshot(
            deviceLabel: deviceLabel,
            status: status,
            files: files,
            historyRuns: runs,
            prompt: prompt,
            externalSources: external
        )
        errorMessage = nil
    }

    var isLiveOnline: Bool { state == .connected && errorMessage == nil }

    var isSettingsWritable: Bool {
        isLiveOnline && !settingsFeedFailed && liveSettingsState?.state == "writable"
    }

    var settingsAccess: SettingsMemoryV2SettingsAccess {
        // useGoat2MemorySettings.ts:103-114
        let reason: String?
        if !isLiveOnline {
            reason = GoatL10n.sourceText("Reconnect this environment to change memory settings.")
        } else if settingsFeedFailed {
            reason = GoatL10n.sourceText("Memory settings could not be loaded from \(deviceLabel).")
        } else if let current = liveSettingsState {
            switch current.state {
            case "outdated":
                reason = GoatL10n.sourceText("Update GOAT on \(deviceLabel) to change these settings from your phone.")
            case "no_permission":
                reason = GoatL10n.sourceText("This phone is not allowed to change settings on \(deviceLabel).")
            default:
                reason = nil
            }
        } else {
            reason = GoatL10n.sourceText("Loading memory settings from \(deviceLabel)…")
        }
        return SettingsMemoryV2SettingsAccess(busy: settingsBusy, unavailableReason: reason)
    }

    func saveSettingsPatch(_ patch: GoatCoreMemorySettingsPatch) async throws {
        guard let environmentID, isSettingsWritable else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Reconnect this environment to change memory settings."))
        }
        guard !settingsBusy else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Another memory setting is still saving."))
        }
        let gen = connectionGeneration
        settingsBusy = true
        await syncV2()
        do {
            try await client.updateMemorySettings(environmentID: environmentID, patch: patch)
            if gen == connectionGeneration {
                settingsBusy = false
            } else {
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("The connection changed before \(deviceLabel) confirmed the change."))
            }
            if let current = liveSettingsState {
                let old = current.settings
                liveSettingsState = GoatCoreMemorySettingsState(
                    state: current.state,
                    settings: GoatCoreMemorySettings(
                        memoryEnabled: patch.memoryEnabled ?? old.memoryEnabled,
                        episodicRetention: patch.memoryEpisodicRetention ?? old.episodicRetention,
                        dreamEnabled: patch.memoryDreamEnabled ?? old.dreamEnabled,
                        dreamRequireL1Approval: patch.memoryDreamRequireL1Approval ?? old.dreamRequireL1Approval,
                        dreamAuthorizedProviders: patch.memoryDreamAuthorizedProviders ?? old.dreamAuthorizedProviders
                    )
                )
            }
            await syncV2()
        } catch {
            if gen == connectionGeneration {
                settingsBusy = false
                await syncV2()
            }
            throw error
        }
    }

    func buildActions() -> SettingsMemoryV2Actions {
        guard let environmentID, isLiveOnline else { return SettingsMemoryV2Actions() }
        var actions = SettingsMemoryV2Actions(
            onResetBotMemory: { [weak self] botID in
                guard let self else { return }
                _ = try await self.client.resetBotMemory(environmentID: environmentID, botID: botID)
            },
            onRemoveFile: { [weak self] path in
                guard let self else { throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Connection closed.")) }
                let doc = try await self.client.readMemoryFile(environmentID: environmentID, path: path, includeHistory: false)
                _ = try await self.client.removeMemoryFile(environmentID: environmentID, path: path, baseRevision: doc.revision)
                return doc.content
            },
            onUndoRemove: { [weak self] path, content in
                guard let self else { throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Connection closed.")) }
                do {
                    _ = try await self.client.writeMemoryFile(environmentID: environmentID, path: path, content: content, baseRevision: "")
                    if let status = self.liveStatus {
                        try? await self.refresh(environmentID: environmentID, status: status)
                        await self.syncV2()
                    }
                    return .restored
                } catch let core as GoatCoreError {
                    if case .rpcFailure(let msg) = core, msg.localizedCaseInsensitiveContains("conflict") {
                        return .conflict
                    }
                    throw core
                }
            },
            onPermanentForgetFile: { [weak self] path in
                guard let self else { return }
                _ = try await self.client.forgetMemoryFile(environmentID: environmentID, path: path)
            },
            onLoadFileHistory: { [weak self] path in
                guard let self, let file = self.v2.snapshot?.files.first(where: { $0.path == path }) else {
                    throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Memory file not found: \(path)"))
                }
                let doc = try await self.client.readMemoryFile(environmentID: environmentID, path: path, includeHistory: true)
                return SettingsMemoryV2Builder.withHistory(file, document: doc)
            },
            onSearch: { [weak self] query in
                guard let self else { throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Connection closed.")) }
                let result = try await self.client.searchMemory(environmentID: environmentID, query: query)
                return SettingsMemoryV2SearchResponse(
                    hits: result.hits.map { SettingsMemoryV2SearchHit(path: $0.path, line: $0.line, endLine: $0.endLine, excerpt: $0.excerpt) },
                    incomplete: result.incomplete
                )
            },
            onRevertRun: { [weak self] runID in
                guard let self else { throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Connection closed.")) }
                let gen = self.connectionGeneration
                let result: GoatCoreMemoryRevertResult
                if let directReverter = self.client as? any GoatCoreMemoryRunReverting {
                    result = try await directReverter.revertMemoryRun(environmentID: environmentID, runID: runID)
                } else {
                    let live = try await mobileLiveClient(self.client)
                    result = try await live.revertMemoryRun(environmentID: environmentID, runID: runID)
                }
                if gen == self.connectionGeneration, let status = self.liveStatus {
                    try? await self.refresh(environmentID: environmentID, status: status, generation: gen)
                    if gen == self.connectionGeneration {
                        await self.syncV2()
                    }
                }
                return SettingsMemoryV2RevertFeedback(
                    restoredCount: result.restoredFiles.count,
                    skippedTombstoned: result.skippedTombstoned,
                    mergedPaths: result.mergedWithLaterEdits
                )
            }
        )
        if accessSnapshot?.allows(.write) != true {
            // Editing needs the same scope as removing.
            actions.onResetBotMemory = nil
            actions.onRemoveFile = nil
            actions.onUndoRemove = nil
            actions.onPermanentForgetFile = nil
            actions.onRevertRun = nil
        } else {
            actions.onReadFileText = { [weak self] path in
                guard let self else { throw CancellationError() }
                return try await self.readFileText(environmentID: environmentID, path: path)
            }
            actions.onSaveFileText = { [weak self] path, content, baseRevision, allowShrink in
                guard let self else { throw CancellationError() }
                return try await self.saveFileText(
                    environmentID: environmentID, path: path, content: content, baseRevision: baseRevision, allowShrink: allowShrink
                )
            }
        }
        if isSettingsWritable {
            actions.onToggleMemory = { [weak self] enabled in
                try await self?.saveSettingsPatch(.init(memoryEnabled: enabled))
            }
            actions.onChangeRetention = { [weak self] retention in
                try await self?.saveSettingsPatch(.init(memoryEpisodicRetention: retention))
            }
            actions.onToggleL1Approval = { [weak self] require in
                try await self?.saveSettingsPatch(.init(memoryDreamRequireL1Approval: require))
            }
            actions.onToggleDreamEnabled = { [weak self] enabled in
                try await self?.saveSettingsPatch(.init(memoryDreamEnabled: enabled))
            }
        }
        return actions
    }

    func buildDreamConsent() -> SettingsMemoryV2DreamConsent? {
        guard let current = liveSettingsState else { return nil }
        let onSet: (@MainActor (String, Bool) async throws -> Void)?
        if isSettingsWritable {
            onSet = { [weak self] instanceID, allowed in
                guard let self else { return }
                let latest = self.liveSettingsState?.settings.dreamAuthorizedProviders ?? current.settings.dreamAuthorizedProviders
                let next = SettingsMemoryDreamConsentRules.toggled(latest, provider: instanceID, allowed: allowed)
                try await self.saveSettingsPatch(.init(memoryDreamAuthorizedProviders: next))
            }
        } else {
            onSet = nil
        }
        return SettingsMemoryV2DreamConsent(
            providers: dreamProviders,
            authorized: current.settings.dreamAuthorizedProviders,
            onSetConsent: onSet
        )
    }

    func syncV2() async {
        let merged = baseV2Snapshot.map { base in
            liveSettingsState.map { base.applying(liveSettings: $0.settings) } ?? base
        }
        await v2.applyUpdate(
            snapshot: merged,
            deviceLabel: deviceLabel,
            online: isLiveOnline,
            actions: buildActions(),
            dreamConsent: buildDreamConsent(),
            settingsAccess: settingsAccess
        )
    }
}
