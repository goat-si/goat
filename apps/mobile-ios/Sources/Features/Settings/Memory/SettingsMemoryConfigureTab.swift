import SwiftUI

/// Configure tab of MemoryV2Screen (apps/mobile/src/features/settings/MemoryV2Screen.tsx:1272-1561).
struct SettingsMemoryConfigureTab: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsMemoryV2ViewModel
    var legacySections: SettingsMemoryConfigureSectionsView? = nil

    var body: some View {
        if let snapshot = model.snapshot {
            memoryAndRetentionSection
            dreamingSection(snapshot: snapshot)
            providerAccessSection
            semanticSearchSection(snapshot: snapshot)
            syncSection(snapshot: snapshot)
            botIsolationSection(snapshot: snapshot)
            storageHealthSection(snapshot: snapshot)
            if let legacySections {
                legacySections
            }
        }
    }

    private var memoryAndRetentionSection: some View {
        Section {
            if let reason = model.settingsAccess.unavailableReason {
                Text(reason)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.groupedCard.color)
            }
            if model.actions.onToggleMemory != nil {
                SettingsSymbolToggle(
                    symbol: "book",
                    label: GoatL10n.sourceText("Use GOAT memory in conversations"),
                    isOn: Binding(
                        get: { model.memoryEnabled },
                        set: { next in Task { await model.toggleMemory(next) } }
                    )
                )
                .disabled(model.settingsBusy)
            } else {
                readOnlyRow(symbol: "book", label: GoatL10n.sourceText("Use GOAT memory in conversations"), value: model.memoryEnabled ? GoatL10n.sourceText("On") : GoatL10n.sourceText("Off"))
            }

            if model.actions.onChangeRetention != nil {
                Picker(selection: Binding(
                    get: { model.retention },
                    set: { next in Task { await model.changeRetention(next) } }
                )) {
                    ForEach(SettingsMemoryV2Helpers.retentionOptions) { option in
                        Text(option.label).tag(option.value)
                    }
                } label: {
                    HStack(spacing: 12) {
                        Image(systemName: "clock")
                            .foregroundStyle(palette.icon.color)
                            .frame(width: 24)
                            .accessibilityHidden(true)
                        Text(GoatL10n.sourceText("Keep daily notes"))
                            .foregroundStyle(palette.foreground.color)
                    }
                }
                .pickerStyle(.menu)
                .disabled(model.settingsBusy)
                .listRowBackground(palette.groupedCard.color)
            } else {
                readOnlyRow(symbol: "clock", label: GoatL10n.sourceText("Keep daily notes"), value: SettingsMemoryV2Helpers.retentionLabel(for: model.retention))
            }

            if model.actions.onToggleL1Approval != nil {
                SettingsSymbolToggle(
                    symbol: "checkmark.circle",
                    label: GoatL10n.sourceText("Require approval before Dreaming edits MEMORY.md"),
                    subtitle: GoatL10n.sourceText("Holds global rule updates for 1-click review instead of applying automatically."),
                    isOn: Binding(
                        get: { model.requireL1Approval },
                        set: { next in Task { await model.toggleL1Approval(next) } }
                    )
                )
                .disabled(model.settingsBusy)
            } else {
                readOnlyRow(symbol: "checkmark.circle", label: GoatL10n.sourceText("Require approval before Dreaming edits MEMORY.md"), value: model.requireL1Approval ? GoatL10n.sourceText("On") : GoatL10n.sourceText("Off"))
            }
        } header: {
            Text(GoatL10n.sourceText("Memory & retention"))
        } footer: {
            Text(GoatL10n.sourceText("Memory use and how long daily notes are kept on this device."))
        }
    }

    private func dreamingSection(snapshot: SettingsMemoryV2Snapshot) -> some View {
        let leader = snapshot.dreamLeaderDevice.isEmpty ? GoatL10n.sourceText("Not assigned") : snapshot.dreamLeaderDevice
        return Section {
            if model.actions.onToggleDreamEnabled != nil {
                SettingsSymbolToggle(
                    symbol: "clock",
                    label: GoatL10n.sourceText("Automatic dreaming"),
                    isOn: Binding(
                        get: { model.dreamEnabled },
                        set: { next in Task { await model.toggleDreamEnabled(next) } }
                    )
                )
                .disabled(model.settingsBusy)
            } else {
                readOnlyRow(symbol: "clock", label: GoatL10n.sourceText("Automatic dreaming"), value: model.dreamEnabled ? GoatL10n.sourceText("On") : GoatL10n.sourceText("Off"))
            }
            readOnlyRow(symbol: "house", label: GoatL10n.sourceText("Home leader"), value: leader)
            readOnlyRow(symbol: "clock", label: GoatL10n.sourceText("Last run"), value: SettingsMemoryV2Helpers.formatDateLabel(snapshot.dreamLastRunAt))
            statRow(label: GoatL10n.sourceText("Pending sessions"), value: GoatL10n.sourceText("\(snapshot.dreamPendingSessions.formatted()) sessions pending"))

            if let stage = model.dreamStage {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 12) {
                        ForEach(SettingsMemoryV2DreamStage.allCases, id: \.rawValue) { item in
                            Text(item.label)
                                .font(item == stage ? .footnote.weight(.semibold) : .footnote)
                                .foregroundStyle(item == stage ? palette.foreground.color : palette.foregroundMuted.color)
                        }
                    }
                }
                .listRowBackground(palette.groupedCard.color)
                if model.actions.onCancelDream != nil {
                    Button {
                        Task { await model.cancelDream() }
                    } label: {
                        Label(GoatL10n.sourceText("Cancel"), systemImage: "xmark")
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
            } else if model.actions.onDreamNow != nil {
                Button {
                    Task { await model.startDreamNow() }
                } label: {
                    Label(GoatL10n.sourceText("Dream now"), systemImage: "play")
                }
                .listRowBackground(palette.groupedCard.color)
            }
        } header: {
            Text(GoatL10n.sourceText("Consolidation (Dreaming)"))
        } footer: {
            Text(snapshot.isDreamLeader
                ? GoatL10n.sourceText("Organizes daily notes into topic pages every 24 hours after 5 or more conversations.")
                : GoatL10n.sourceText("Managed by Home device (\(leader)). Manual runs queue on Home."))
        }
    }

    @ViewBuilder
    private var providerAccessSection: some View {
        if let consent = model.dreamConsent {
            Section {
                if model.consentRows.isEmpty && consent.providers != nil {
                    Text(GoatL10n.sourceText("Sign in to a ready provider to authorize it."))
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.groupedCard.color)
                } else {
                    ForEach(model.consentRows) { provider in
                        let allowed = model.authorizedProviders.contains(provider.instanceID)
                        if consent.onSetConsent != nil {
                            SettingsSymbolToggle(
                                symbol: "lock.shield",
                                label: provider.name,
                                subtitle: GoatL10n.sourceText("Allow \(provider.name) to receive sanitized memory"),
                                isOn: Binding(
                                    get: { allowed },
                                    set: { next in Task { await model.setDreamConsent(instanceID: provider.instanceID, allowed: next) } }
                                )
                            )
                            .disabled(model.settingsBusy || (!allowed && !provider.canAuthorize))
                        } else {
                            readOnlyRow(symbol: "lock.shield", label: provider.name, value: allowed ? GoatL10n.sourceText("Allowed") : GoatL10n.sourceText("Not allowed"))
                        }
                    }
                }
            } header: {
                Text(GoatL10n.sourceText("Provider access"))
            } footer: {
                Text(GoatL10n.sourceText("Dreaming can send sanitized memory from this machine to the providers you allow. Turning a provider off stops future Dreaming runs from using it."))
            }
        }
    }

    private func semanticSearchSection(snapshot: SettingsMemoryV2Snapshot) -> some View {
        Section {
            if model.actions.onToggleSemantic != nil {
                SettingsSymbolToggle(
                    symbol: "magnifyingglass",
                    label: GoatL10n.sourceText("Semantic recall"),
                    isOn: Binding(
                        get: { model.semanticEnabled },
                        set: { next in Task { await model.toggleSemantic(next) } }
                    )
                )
            } else {
                readOnlyRow(symbol: "magnifyingglass", label: GoatL10n.sourceText("Semantic recall"), value: model.semanticEnabled ? GoatL10n.sourceText("On") : GoatL10n.sourceText("Off"))
            }
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: "info.circle")
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 24)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(GoatL10n.sourceText("Local search model"))
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                    Text(SettingsMemoryV2Helpers.formatSemanticStateLabel(snapshot.semantic))
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            .listRowBackground(palette.groupedCard.color)
            statRow(label: GoatL10n.sourceText("Indexed sections"), value: GoatL10n.sourceText("\(snapshot.semantic.indexedSections.formatted()) indexed sections"))

            if model.actions.onSemanticAction != nil,
               snapshot.semantic.state == .notDownloaded || snapshot.semantic.state == .error {
                Button {
                    Task { await model.runSemanticAction("download") }
                } label: {
                    Label(snapshot.semantic.state == .error ? GoatL10n.sourceText("Retry download") : GoatL10n.sourceText("Download model"), systemImage: "arrow.down.circle")
                }
                .listRowBackground(palette.groupedCard.color)
            }
            if model.actions.onSemanticAction != nil {
                Button {
                    Task { await model.runSemanticAction("rebuild") }
                } label: {
                    Label(GoatL10n.sourceText("Rebuild index"), systemImage: "arrow.clockwise")
                }
                .listRowBackground(palette.groupedCard.color)
            }
        } header: {
            Text(GoatL10n.sourceText("Local semantic search"))
        } footer: {
            Text(GoatL10n.sourceText("Finds relevant pages by meaning on this device. Keyword search remains available."))
        }
    }

    private func syncSection(snapshot: SettingsMemoryV2Snapshot) -> some View {
        Section {
            if model.actions.onToggleSync != nil {
                SettingsSymbolToggle(
                    symbol: "point.3.connected.trianglepath.dotted",
                    label: GoatL10n.sourceText("Sync across your devices"),
                    isOn: Binding(
                        get: { model.syncEnabled },
                        set: { next in Task { await model.toggleSync(next) } }
                    )
                )
            } else {
                readOnlyRow(symbol: "point.3.connected.trianglepath.dotted", label: GoatL10n.sourceText("Sync across your devices"), value: model.syncEnabled ? GoatL10n.sourceText("On") : GoatL10n.sourceText("Off"))
            }
            statRow(label: GoatL10n.sourceText("Pending removals"), value: "\(snapshot.sync.pendingRemovals)")
            if snapshot.sync.peers.isEmpty {
                Text(GoatL10n.sourceText("No other devices are paired yet."))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.groupedCard.color)
            } else {
                ForEach(snapshot.sync.peers) { peer in
                    HStack(alignment: .top, spacing: 12) {
                        Image(systemName: "desktopcomputer")
                            .foregroundStyle(palette.icon.color)
                            .frame(width: 24)
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(peer.name)
                                .font(.body)
                                .foregroundStyle(palette.foreground.color)
                            Text("\(peer.connected ? GoatL10n.sourceText("Connected") : GoatL10n.sourceText("Offline")) · \(SettingsMemoryV2Helpers.formatDateLabel(peer.lastSyncAt))")
                                .font(.footnote)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
            }
            if model.actions.onSyncNow != nil {
                Button {
                    Task { await model.syncNow() }
                } label: {
                    Label(GoatL10n.sourceText("Sync now"), systemImage: "arrow.clockwise")
                }
                .listRowBackground(palette.groupedCard.color)
            }
        } header: {
            Text(GoatL10n.sourceText("Sync across devices"))
        } footer: {
            Text(GoatL10n.sourceText("Copies shared memory to your trusted devices. Thread notes stay on each device."))
        }
    }

    @ViewBuilder
    private func botIsolationSection(snapshot: SettingsMemoryV2Snapshot) -> some View {
        if snapshot.botConfigurationAvailable {
            Section {
                if model.effectiveBots.isEmpty {
                    Text(GoatL10n.sourceText("No bots configured yet."))
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.groupedCard.color)
                } else {
                    ForEach(model.effectiveBots) { bot in
                        if model.actions.onToggleBotExcludeShared != nil {
                            SettingsSymbolToggle(
                                symbol: "person.2",
                                label: bot.name,
                                subtitle: GoatL10n.sourceText("Exclude shared account memory"),
                                isOn: Binding(
                                    get: { bot.excludeSharedMemory },
                                    set: { next in Task { await model.toggleBotExcludeShared(botID: bot.botID, excluded: next) } }
                                )
                            )
                        } else {
                            readOnlyRow(symbol: "person.2", label: bot.name, value: bot.excludeSharedMemory ? GoatL10n.sourceText("On") : GoatL10n.sourceText("Off"))
                        }
                        Button {
                            model.previewBotEffectivePrompt(botID: bot.botID)
                        } label: {
                            Label(GoatL10n.sourceText("Preview effective prompt · \(bot.name)"), systemImage: "eye")
                        }
                        .listRowBackground(palette.groupedCard.color)
                        if model.actions.onResetBotMemory != nil {
                            Button(role: .destructive) {
                                model.resetBotTarget = bot.botID
                            } label: {
                                Label(GoatL10n.sourceText("Reset bot memory · \(bot.name)"), systemImage: "trash")
                                    .foregroundStyle(palette.danger.color)
                            }
                            .listRowBackground(palette.groupedCard.color)
                        }
                    }
                }
            } header: {
                Text(GoatL10n.sourceText("Per-bot memory isolation"))
            } footer: {
                Text(GoatL10n.sourceText("Choose whether each bot can read and contribute to shared account memory."))
            }
        }
    }

    private func storageHealthSection(snapshot: SettingsMemoryV2Snapshot) -> some View {
        Section {
            storageMeterRow(label: GoatL10n.sourceText("Memory files"), bytes: snapshot.storage.filesBytes, quotaBytes: snapshot.storage.quotaBytes)
            storageMeterRow(label: GoatL10n.sourceText("Recent changes"), bytes: snapshot.storage.historyBytes, quotaBytes: snapshot.storage.quotaBytes)
            storageMeterRow(label: GoatL10n.sourceText("Search index"), bytes: snapshot.storage.searchIndexBytes, quotaBytes: snapshot.storage.quotaBytes)
            storageMeterRow(label: GoatL10n.sourceText("Sync queue"), bytes: snapshot.storage.syncQueueBytes, quotaBytes: snapshot.storage.quotaBytes)
            if model.actions.onCompact != nil {
                Button {
                    Task { await model.compactStorage() }
                } label: {
                    Label(GoatL10n.sourceText("Compact"), systemImage: "internaldrive")
                }
                .listRowBackground(palette.groupedCard.color)
            }
        } header: {
            Text(GoatL10n.sourceText("Storage health"))
        } footer: {
            Text(GoatL10n.sourceText("Space used by saved memory files, recent changes, search index, and sync queue."))
        }
    }

    private func readOnlyRow(symbol: String, label: String, value: String) -> some View {
        HStack(spacing: 12) {
            Image(systemName: symbol)
                .foregroundStyle(palette.icon.color)
                .frame(width: 24)
                .accessibilityHidden(true)
            Text(label)
                .font(.body)
                .foregroundStyle(palette.foreground.color)
            Spacer(minLength: 8)
            Text(value)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(label), \(value)")
        .listRowBackground(palette.groupedCard.color)
    }

    private func statRow(label: String, value: String) -> some View {
        HStack {
            Text(label)
                .font(.body)
                .foregroundStyle(palette.foreground.color)
            Spacer(minLength: 8)
            Text(value)
                .font(.footnote)
                .monospacedDigit()
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .listRowBackground(palette.groupedCard.color)
    }

    private func storageMeterRow(label: String, bytes: Int, quotaBytes: Int) -> some View {
        let ratio = quotaBytes > 0 ? min(1.0, max(0.0, Double(bytes) / Double(quotaBytes))) : 0.0
        return VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(label)
                    .font(.footnote)
                    .foregroundStyle(palette.foreground.color)
                Spacer(minLength: 8)
                Text(SettingsMemoryV2Helpers.formatBytes(bytes))
                    .font(.footnote)
                    .monospacedDigit()
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            GeometryReader { proxy in
                ZStack(alignment: .leading) {
                    Capsule()
                        .fill(palette.recessedTray.color)
                    Capsule()
                        .fill(palette.foregroundMuted.color)
                        .frame(width: max(0, proxy.size.width * ratio))
                }
            }
            .frame(height: 6)
        }
        .padding(.vertical, 2)
        .listRowBackground(palette.groupedCard.color)
    }
}
