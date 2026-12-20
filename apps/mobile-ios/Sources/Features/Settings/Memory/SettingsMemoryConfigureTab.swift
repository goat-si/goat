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
                    label: "Use GOAT memory in conversations",
                    isOn: Binding(
                        get: { model.memoryEnabled },
                        set: { next in Task { await model.toggleMemory(next) } }
                    )
                )
                .disabled(model.settingsBusy)
            } else {
                readOnlyRow(symbol: "book", label: "Use GOAT memory in conversations", value: model.memoryEnabled ? "On" : "Off")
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
                        Text("Keep daily notes")
                            .foregroundStyle(palette.foreground.color)
                    }
                }
                .pickerStyle(.menu)
                .disabled(model.settingsBusy)
                .listRowBackground(palette.groupedCard.color)
            } else {
                readOnlyRow(symbol: "clock", label: "Keep daily notes", value: SettingsMemoryV2Helpers.retentionLabel(for: model.retention))
            }

            if model.actions.onToggleL1Approval != nil {
                SettingsSymbolToggle(
                    symbol: "checkmark.circle",
                    label: "Require approval before Dreaming edits MEMORY.md",
                    subtitle: "Holds global rule updates for 1-click review instead of applying automatically.",
                    isOn: Binding(
                        get: { model.requireL1Approval },
                        set: { next in Task { await model.toggleL1Approval(next) } }
                    )
                )
                .disabled(model.settingsBusy)
            } else {
                readOnlyRow(symbol: "checkmark.circle", label: "Require approval before Dreaming edits MEMORY.md", value: model.requireL1Approval ? "On" : "Off")
            }
        } header: {
            Text("Memory & retention")
        } footer: {
            Text("Memory use and how long daily notes are kept on this device.")
        }
    }

    private func dreamingSection(snapshot: SettingsMemoryV2Snapshot) -> some View {
        let leader = snapshot.dreamLeaderDevice.isEmpty ? "Not assigned" : snapshot.dreamLeaderDevice
        return Section {
            if model.actions.onToggleDreamEnabled != nil {
                SettingsSymbolToggle(
                    symbol: "clock",
                    label: "Automatic dreaming",
                    isOn: Binding(
                        get: { model.dreamEnabled },
                        set: { next in Task { await model.toggleDreamEnabled(next) } }
                    )
                )
                .disabled(model.settingsBusy)
            } else {
                readOnlyRow(symbol: "clock", label: "Automatic dreaming", value: model.dreamEnabled ? "On" : "Off")
            }
            readOnlyRow(symbol: "house", label: "Home leader", value: leader)
            readOnlyRow(symbol: "clock", label: "Last run", value: SettingsMemoryV2Helpers.formatDateLabel(snapshot.dreamLastRunAt))
            statRow(label: "Pending sessions", value: "\(snapshot.dreamPendingSessions) sessions pending")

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
                        Label("Cancel", systemImage: "xmark")
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
            } else if model.actions.onDreamNow != nil {
                Button {
                    Task { await model.startDreamNow() }
                } label: {
                    Label("Dream now", systemImage: "play")
                }
                .listRowBackground(palette.groupedCard.color)
            }
        } header: {
            Text("Consolidation (Dreaming)")
        } footer: {
            Text(snapshot.isDreamLeader
                ? "Organizes daily notes into topic pages every 24 hours after 5 or more conversations."
                : "Managed by Home device (\(leader)). Manual runs queue on Home.")
        }
    }

    @ViewBuilder
    private var providerAccessSection: some View {
        if let consent = model.dreamConsent {
            Section {
                if model.consentRows.isEmpty && consent.providers != nil {
                    Text("Sign in to a ready provider to authorize it.")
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
                                subtitle: "Allow \(provider.name) to receive sanitized memory",
                                isOn: Binding(
                                    get: { allowed },
                                    set: { next in Task { await model.setDreamConsent(instanceID: provider.instanceID, allowed: next) } }
                                )
                            )
                            .disabled(model.settingsBusy || (!allowed && !provider.canAuthorize))
                        } else {
                            readOnlyRow(symbol: "lock.shield", label: provider.name, value: allowed ? "Allowed" : "Not allowed")
                        }
                    }
                }
            } header: {
                Text("Provider access")
            } footer: {
                Text("Dreaming can send sanitized memory from this machine to the providers you allow. Turning a provider off stops future Dreaming runs from using it.")
            }
        }
    }

    private func semanticSearchSection(snapshot: SettingsMemoryV2Snapshot) -> some View {
        Section {
            if model.actions.onToggleSemantic != nil {
                SettingsSymbolToggle(
                    symbol: "magnifyingglass",
                    label: "Semantic recall",
                    isOn: Binding(
                        get: { model.semanticEnabled },
                        set: { next in Task { await model.toggleSemantic(next) } }
                    )
                )
            } else {
                readOnlyRow(symbol: "magnifyingglass", label: "Semantic recall", value: model.semanticEnabled ? "On" : "Off")
            }
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: "info.circle")
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 24)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Local search model")
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                    Text(SettingsMemoryV2Helpers.formatSemanticStateLabel(snapshot.semantic))
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            .listRowBackground(palette.groupedCard.color)
            statRow(label: "Indexed sections", value: "\(snapshot.semantic.indexedSections) indexed sections")

            if model.actions.onSemanticAction != nil,
               snapshot.semantic.state == .notDownloaded || snapshot.semantic.state == .error {
                Button {
                    Task { await model.runSemanticAction("download") }
                } label: {
                    Label(snapshot.semantic.state == .error ? "Retry download" : "Download model", systemImage: "arrow.down.circle")
                }
                .listRowBackground(palette.groupedCard.color)
            }
            if model.actions.onSemanticAction != nil {
                Button {
                    Task { await model.runSemanticAction("rebuild") }
                } label: {
                    Label("Rebuild index", systemImage: "arrow.clockwise")
                }
                .listRowBackground(palette.groupedCard.color)
            }
        } header: {
            Text("Local semantic search")
        } footer: {
            Text("Finds relevant pages by meaning on this device. Keyword search remains available.")
        }
    }

    private func syncSection(snapshot: SettingsMemoryV2Snapshot) -> some View {
        Section {
            if model.actions.onToggleSync != nil {
                SettingsSymbolToggle(
                    symbol: "point.3.connected.trianglepath.dotted",
                    label: "Sync across your devices",
                    isOn: Binding(
                        get: { model.syncEnabled },
                        set: { next in Task { await model.toggleSync(next) } }
                    )
                )
            } else {
                readOnlyRow(symbol: "point.3.connected.trianglepath.dotted", label: "Sync across your devices", value: model.syncEnabled ? "On" : "Off")
            }
            statRow(label: "Pending removals", value: "\(snapshot.sync.pendingRemovals)")
            if snapshot.sync.peers.isEmpty {
                Text("No other devices are paired yet.")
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
                            Text("\(peer.connected ? "Connected" : "Offline") · \(SettingsMemoryV2Helpers.formatDateLabel(peer.lastSyncAt))")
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
                    Label("Sync now", systemImage: "arrow.clockwise")
                }
                .listRowBackground(palette.groupedCard.color)
            }
        } header: {
            Text("Sync across devices")
        } footer: {
            Text("Copies shared memory to your trusted devices. Thread notes stay on each device.")
        }
    }

    @ViewBuilder
    private func botIsolationSection(snapshot: SettingsMemoryV2Snapshot) -> some View {
        if snapshot.botConfigurationAvailable {
            Section {
                if model.effectiveBots.isEmpty {
                    Text("No bots configured yet.")
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.groupedCard.color)
                } else {
                    ForEach(model.effectiveBots) { bot in
                        if model.actions.onToggleBotExcludeShared != nil {
                            SettingsSymbolToggle(
                                symbol: "person.2",
                                label: bot.name,
                                subtitle: "Exclude shared account memory",
                                isOn: Binding(
                                    get: { bot.excludeSharedMemory },
                                    set: { next in Task { await model.toggleBotExcludeShared(botID: bot.botID, excluded: next) } }
                                )
                            )
                        } else {
                            readOnlyRow(symbol: "person.2", label: bot.name, value: bot.excludeSharedMemory ? "On" : "Off")
                        }
                        Button {
                            model.previewBotEffectivePrompt(botID: bot.botID)
                        } label: {
                            Label("Preview effective prompt · \(bot.name)", systemImage: "eye")
                        }
                        .listRowBackground(palette.groupedCard.color)
                        if model.actions.onResetBotMemory != nil {
                            Button(role: .destructive) {
                                model.resetBotTarget = bot.botID
                            } label: {
                                Label("Reset bot memory · \(bot.name)", systemImage: "trash")
                                    .foregroundStyle(palette.danger.color)
                            }
                            .listRowBackground(palette.groupedCard.color)
                        }
                    }
                }
            } header: {
                Text("Per-bot memory isolation")
            } footer: {
                Text("Choose whether each bot can read and contribute to shared account memory.")
            }
        }
    }

    private func storageHealthSection(snapshot: SettingsMemoryV2Snapshot) -> some View {
        Section {
            storageMeterRow(label: "Memory files", bytes: snapshot.storage.filesBytes, quotaBytes: snapshot.storage.quotaBytes)
            storageMeterRow(label: "Recent changes", bytes: snapshot.storage.historyBytes, quotaBytes: snapshot.storage.quotaBytes)
            storageMeterRow(label: "Search index", bytes: snapshot.storage.searchIndexBytes, quotaBytes: snapshot.storage.quotaBytes)
            storageMeterRow(label: "Sync queue", bytes: snapshot.storage.syncQueueBytes, quotaBytes: snapshot.storage.quotaBytes)
            if model.actions.onCompact != nil {
                Button {
                    Task { await model.compactStorage() }
                } label: {
                    Label("Compact", systemImage: "internaldrive")
                }
                .listRowBackground(palette.groupedCard.color)
            }
        } header: {
            Text("Storage health")
        } footer: {
            Text("Space used by saved memory files, recent changes, search index, and sync queue.")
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
