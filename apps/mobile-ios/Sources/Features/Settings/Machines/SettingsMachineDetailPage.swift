import SwiftUI

/// Environment detail (SettingsEnvironmentDetailRouteScreen.tsx:269-400, SettingsEnvironmentDetail--default-hub-relay.png).
/// Title is the machine name (RN :270), falling back to the route title when the id is unknown.
public struct SettingsMachineDetailPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @Bindable private var model: SettingsMachineDetailViewModel
    @State private var showPermissions = false
    @State private var showComputerUseAdvanced = false
    @State private var worktrees: WorktreeInventoryViewModel?
    @State private var cloudAgents: CloudAgentsModel?

    public init(model: SettingsMachineDetailViewModel) {
        self.model = model
    }

    public var body: some View {
        List {
            if model.isMissing {
                Section {
                    Text(model.missingCopy)
                        .font(.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(Color.clear)
                }
            } else if let connection = model.connection {
                connectionSection(connection)

                if let role = model.hubRole {
                    hubRoleSection(role)
                }

                if model.showsProviderSection || model.canRefreshProviders {
                    Section {
                        ForEach(model.providerStatusRows) { providerStatusRow($0) }
                        ForEach(model.providerSignInActions) { action in
                            SettingsMachineActionRow(title: action.title, systemImage: "person.crop.circle",
                                                     accessibilityLabel: action.title) { model.openProviderSignIn(action) }
                                .listRowBackground(palette.card.color)
                        }
                        if model.canRefreshProviders {
                            let title = model.isRefreshingProviders
                                ? SettingsL10n.pair(en: "Refreshing providers…", ko: "프로바이더 새로 고치는 중…", locale: locale)
                                : SettingsL10n.pair(en: "Refresh providers", ko: "프로바이더 새로 고침", locale: locale)
                            SettingsMachineActionRow(title: title, systemImage: "arrow.clockwise", accessibilityLabel: title) {
                                Task { await model.refreshProviders() }
                            }
                            .disabled(model.isRefreshingProviders)
                            .listRowBackground(palette.card.color)
                        }
                        if let error = model.providersRefreshError {
                            Text(error)
                                .font(.footnote)
                                .foregroundStyle(palette.danger.color)
                                .listRowBackground(palette.card.color)
                        }
                    } header: {
                        sectionHeader(localized("Providers"))
                    }
                }

                if let direct = model.directConnection {
                    directConnectionSection(direct)
                    directModeSection(direct)
                    directAddressesSection(direct)
                }

                if let computerUse = model.computerUse {
                    computerUseSection(computerUse)
                }

                if model.showsServerControlEntries {
                    serverControlsSection
                }

                if model.showsWorktrees {
                    worktreesSection
                }

                if model.showsCloudAgents {
                    Section {
                        SettingsMachineActionRow(title: CloudAgentsText.title(), systemImage: "cloud",
                                                 accessibilityLabel: CloudAgentsText.title()) { cloudAgents = model.makeCloudAgents() }
                            .listRowBackground(palette.card.color)
                    }
                }

                if model.canCheckForUpdates || model.showsGoatVersion {
                    updatesSection
                }

                if let skillsModel = model.skillsModel, model.isMachineOnline {
                    SettingsSkillsSection(model: skillsModel)
                }

                if model.showsRoutes {
                    routesSection
                }

                if model.showsMemoryEntry {
                    Section {
                        Button {
                            model.openMemory()
                        } label: {
                            HStack(spacing: 12) {
                                Image(systemName: "book")
                                    .font(.body)
                                    .foregroundStyle(palette.icon.color)
                                    .frame(width: 24)
                                Text(localized("Memory · \(model.title)"))
                                    .font(.body)
                                    .foregroundStyle(palette.foreground.color)
                                Spacer()
                                Image(systemName: "chevron.right")
                                    .font(.footnote.weight(.semibold))
                                    .foregroundStyle(palette.iconMuted.color)
                            }
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .listRowBackground(palette.card.color)
                    }
                }

                if model.showsSecretProviders {
                    Section {
                        Button { model.openSecretProviders() } label: {
                            HStack(spacing: 12) {
                                Image(systemName: "key")
                                    .font(.body)
                                    .foregroundStyle(palette.icon.color)
                                    .frame(width: 24)
                                    .accessibilityHidden(true)
                                Text(SecretProvidersL10n.title)
                                    .font(.body)
                                    .foregroundStyle(palette.foreground.color)
                                Spacer()
                                Image(systemName: "chevron.right")
                                    .font(.footnote.weight(.semibold))
                                    .foregroundStyle(palette.iconMuted.color)
                                    .accessibilityHidden(true)
                            }
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .listRowBackground(palette.card.color)
                    }
                }

                if let error = model.actionError {
                    Section {
                        Text(error)
                            .font(.subheadline)
                            .foregroundStyle(palette.danger.color)
                            .textSelection(.enabled)
                            .listRowBackground(palette.card.color)
                    }
                }

                if let notice = model.notice {
                    Section {
                        Text(notice)
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .textSelection(.enabled)
                            .listRowBackground(palette.card.color)
                    }
                }

                if let note = model.manageNote {
                    Section {
                        Text(note)
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .listRowBackground(Color.clear)
                    }
                }
            }
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .scrollContentBackground(.hidden)
        .background(palette.screen.color)
        .navigationTitle(model.title)
        .alert(model.removePrompt?.title ?? "", isPresented: promptPresented, presenting: model.removePrompt) { prompt in
            Button(prompt.cancelTitle, role: .cancel) { model.cancelRemove() }
            Button(prompt.confirmTitle, role: .destructive) { Task { if await model.confirmRemove(prompt), navigator?.closeMachinePage(environmentID: prompt.machineID) != true { dismiss() } } }
        } message: { prompt in
            Text(prompt.message)
        }
        .alert(model.setAsHubPrompt?.title ?? "", isPresented: setAsHubPresented) {
            Button(localized("Cancel"), role: .cancel) { model.cancelSetAsHub() }
            Button(localized("Set as Hub")) { Task { await model.confirmSetAsHub() } }
        } message: {
            Text(model.setAsHubPrompt?.message ?? "")
        }
        .sheet(item: $worktrees) { WorktreeInventorySheetView(viewModel: $0) }
        .sheet(item: $cloudAgents) { CloudAgentsSheet(model: $0) }
        .settingsSkillDetailSheet(model.skillsModel)
        .onReceive(NotificationCenter.default.publisher(for: .goatCloudAgentsDidChange)) { change in
            guard change.object as? String == model.environmentID else { return }
            Task {
                await model.loadCloudAgents()
                if model.showsCloudAgents { await cloudAgents?.load() }
            }
        }
        .onReceive(
            NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange)
                .throttle(for: .milliseconds(250), scheduler: DispatchQueue.main, latest: true)
        ) { _ in
            Task { await model.refreshHostStateIfChanged() }
        }
        .onReceive(
            NotificationCenter.default.publisher(for: .goatMachineDeviceOverridesDidChange)
                .receive(on: DispatchQueue.main)
        ) { _ in
            model.syncOverridesFromStore()
        }
        .task(id: model.providerConnected) {
            await model.load()
            // After a reconnect the open page shows what the computer says now.
            if !Task.isCancelled, model.showsCloudAgents { await cloudAgents?.load() }
            if !Task.isCancelled { await model.observeProviders() }
        }
    }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    private func localized(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: effectiveLocale) }

    private func sectionHeader(_ text: String) -> some View {
        Text(text)
            .font(.footnote.weight(.medium))
            .foregroundStyle(palette.foregroundMuted.color)
            .textCase(nil)
    }

    private func providerStatusRow(_ row: SettingsMachineProviderStatusRow) -> some View {
        let needsAttention = row.state == .expired || row.state == .error
        return HStack(spacing: 12) {
            Text(row.name)
                .font(.body)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
            Spacer(minLength: 8)
            Text(row.statusText(locale: effectiveLocale))
                .font(.subheadline)
                .foregroundStyle((needsAttention ? palette.danger : palette.foregroundMuted).color)
        }
        .accessibilityElement(children: .combine)
        .listRowBackground(palette.card.color)
    }

    private var worktreesSection: some View {
        Section {
            Button { worktrees = model.makeWorktreeInventory() } label: {
                HStack(spacing: 12) {
                    Image(systemName: "square.stack.3d.up")
                        .font(.body)
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 24)
                        .accessibilityHidden(true)
                    Text(SettingsMachinePageL10n.worktrees)
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                    Spacer()
                    Image(systemName: "chevron.right")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .accessibilityHidden(true)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .listRowBackground(palette.card.color)
        }
    }

    private var updatesSection: some View {
        Section {
            if let version = model.goatVersion {
                HStack(spacing: 12) {
                    Text(SettingsMachinePageL10n.goatVersion)
                        .foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 8)
                    Text(version)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textSelection(.enabled)
                }
                .font(.body)
                .accessibilityElement(children: .combine)
                .listRowBackground(palette.card.color)
            }
            if model.canCheckForUpdates {
                Button {
                    Task { await model.checkForUpdates() }
                } label: {
                    HStack(spacing: 12) {
                        Image(systemName: "arrow.triangle.2.circlepath")
                            .foregroundStyle(palette.icon.color)
                            .frame(width: 24)
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(localized("Check for updates now"))
                                .font(.body)
                                .foregroundStyle(palette.foreground.color)
                            if let text = model.updateCheckText {
                                Text(text)
                                    .font(.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        Spacer()
                        if model.isCheckingForUpdates { ProgressView() }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(model.isCheckingForUpdates)
                .listRowBackground(palette.card.color)
            }
        } header: {
            sectionHeader(localized("Updates"))
        }
    }

    private func connectionSection(_ connection: SettingsMachineRowModel) -> some View {
        Section {
            HStack(alignment: .center, spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Circle()
                            .fill((connection.isConnected ? palette.statusOnline : palette.iconMuted).color)
                            .frame(width: 8, height: 8)
                            .accessibilityHidden(true)
                        Image(systemName: connection.machineSymbol)
                            .font(.footnote)
                            .foregroundStyle(palette.iconMuted.color)
                            .accessibilityHidden(true)
                        Text(connection.label)
                            .font(.body.weight(.semibold))
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        if connection.showsHubBadge {
                            Text(SettingsMachineCopy.hubBadge)
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(palette.screen.color)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 2)
                                .background(palette.foreground.color, in: Capsule())
                        }
                    }
                    if !connection.address.isEmpty {
                        Text(connection.address)
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                    Text(connection.statusText)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
                Spacer(minLength: 8)
                Toggle("", isOn: Binding(
                    get: { model.isConnectionEnabled },
                    set: { model.setConnectionEnabled($0) }
                ))
                .labelsHidden()
                .tint(palette.primary.color)
                .accessibilityLabel(localized("Enable \(connection.label)"))

                Button(action: model.toggleConnection) {
                    Image(systemName: "chevron.down")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .rotationEffect(.degrees(model.connectionExpanded ? 180 : 0))
                        .frame(width: 32, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.settingsRowAction)
                .accessibilityLabel(connection.accessibilityLabel)
            }
            .listRowBackground(palette.card.color)

            if model.connectionExpanded {
                SettingsMachineActionRow(
                    title: model.reconnectTitle,
                    systemImage: "arrow.clockwise",
                    accessibilityLabel: model.reconnectTitle
                ) { Task { await model.reconnect() } }
                    .listRowBackground(palette.card.color)

                SettingsMachineActionRow(
                    title: localized("Remove"),
                    systemImage: "trash",
                    destructive: true,
                    accessibilityLabel: model.removeAccessibility
                ) { model.requestRemove() }
                    .listRowBackground(palette.card.color)
            }
        } header: {
            sectionHeader(localized("Connection"))
        }
    }

    private func hubRoleSection(_ role: SettingsHubRolePresentation) -> some View {
        Section {
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text(role.heading)
                        .font(.body.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                    Spacer()
                    if role.showsBadge {
                        Text(SettingsMachineCopy.hubBadge)
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(palette.screen.color)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 3)
                            .background(palette.foreground.color, in: Capsule())
                    }
                }
                Text(role.copy)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                if let sleep = role.sleepNote {
                    Text(sleep)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let reason = role.disabledReason {
                    Text(reason)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if role.showsSetAsHubButton {
                    Button {
                        model.requestSetAsHub()
                    } label: {
                        Text(localized("Set as Hub"))
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.screen.color)
                            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(role.canSetAsHub ? palette.foreground.color : palette.iconMuted.color.opacity(0.4))
                            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }
                    .buttonStyle(.settingsRowAction)
                    .disabled(!role.canSetAsHub)
                    .padding(.top, 4)
                }
            }
            .padding(.vertical, 4)
            .listRowBackground(palette.card.color)
        } header: {
            sectionHeader(localized("Hub role"))
        }
    }

    private func directConnectionSection(_ direct: SettingsDirectConnectionInfo) -> some View {
        Section {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Image(systemName: direct.symbol)
                        .font(.body.weight(.medium))
                        .foregroundStyle(palette.icon.color)
                    Text(direct.title)
                        .font(.body.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                }
                Text(direct.detail)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                if let explanation = direct.zeroDirectExplanation {
                    Text(explanation)
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let cause = direct.causeCode {
                    Text(localized("Cause: \(cause)"))
                        .font(.caption.monospaced())
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textSelection(.enabled)
                }
                Text(localized("Active path: \(direct.activePathLabel)"))
                    .font(.subheadline)
                    .foregroundStyle(palette.foreground.color)
                if let relays = direct.relaysSummary {
                    Text(localized("Relays this phone dials: \(relays)"))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textSelection(.enabled)
                }
                Button {
                    Task { await model.tryDirectConnection() }
                } label: {
                    HStack(spacing: 8) {
                        if model.tryingDirect {
                            ProgressView().tint(palette.screen.color)
                        } else {
                            Image(systemName: "bolt")
                        }
                        Text(model.tryingDirect ? localized("Trying direct connection…") : localized("Try direct connection"))
                            .font(.subheadline.weight(.medium))
                    }
                    .foregroundStyle(palette.screen.color)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(direct.canTryDirect ? palette.foreground.color : palette.iconMuted.color.opacity(0.65))
                    .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
                .buttonStyle(.settingsRowAction)
                .disabled(!direct.canTryDirect || model.tryingDirect)
                .padding(.top, 2)
            }
            .padding(.vertical, 4)
            .listRowBackground(palette.card.color)
        } header: {
            sectionHeader(localized("Direct connection"))
        }
    }

    private func directModeSection(_ direct: SettingsDirectConnectionInfo) -> some View {
        Section {
            VStack(alignment: .leading, spacing: 10) {
                if let mode = direct.directMode {
                    HStack(spacing: 4) {
                        ForEach(SettingsDirectMode.allCases) { option in
                            let selected = option == mode
                            Text(option.label)
                                .font(.caption.weight(selected ? .semibold : .regular))
                                .foregroundStyle(selected ? palette.foreground.color : palette.foregroundMuted.color)
                                .multilineTextAlignment(.center)
                                .frame(maxWidth: .infinity, minHeight: 36)
                                .padding(.horizontal, 6)
                                .background(selected ? palette.card.color : Color.clear)
                                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                        }
                    }
                    .padding(4)
                    .background(palette.screen.color)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))

                    ForEach(direct.directModeNotes, id: \.self) { note in
                        Text(note)
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }

                    Text(localized("Change this on \(model.title): Settings › Machines › Direct connections."))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                } else if let unavailable = direct.directModeUnavailableText {
                    Text(unavailable)
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            .padding(.vertical, 4)
            .listRowBackground(palette.card.color)
        } header: {
            sectionHeader(localized("This computer's direct mode"))
        }
    }

    private func directAddressesSection(_ direct: SettingsDirectConnectionInfo) -> some View {
        Section {
            let addresses = model.allDirectAddresses
            if addresses.isEmpty {
                Text(localized("No direct addresses saved for \(model.title)."))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.card.color)
            } else {
                ForEach(addresses) { entry in
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(entry.address)
                                .font(.caption.monospaced())
                                .foregroundStyle(palette.foreground.color)
                            Text(entry.displaySubtitle(locale: effectiveLocale))
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        Spacer()
                        if entry.isUserAdded {
                            Button {
                                model.removeDirectAddress(entry.id)
                            } label: {
                                Image(systemName: "trash")
                                    .foregroundStyle(palette.danger.color)
                                    .frame(width: 44, height: 44)
                            }
                            .buttonStyle(.settingsRowAction)
                            .accessibilityLabel(localized("Remove \(entry.address)"))
                        }
                    }
                    .listRowBackground(palette.card.color)
                }
            }

            VStack(alignment: .leading, spacing: 8) {
                if let error = model.directAddressError {
                    Text(error)
                        .font(.caption)
                        .foregroundStyle(palette.danger.color)
                }
                HStack(spacing: 8) {
                    TextField(localized("IP address or name.ts.net, with an optional port"), text: $model.directAddressInput)
                        .autocorrectionDisabled()
                        #if os(iOS)
                        .textInputAutocapitalization(.never)
                        .keyboardType(.URL)
                        #endif
                        .settingsBorderedInput()
                    Button {
                        model.addDirectAddress()
                    } label: {
                        SettingsPrimaryPillLabel(title: localized("+ Add"), compact: true)
                    }
                    .buttonStyle(.settingsRowAction)
                }
            }
            .listRowBackground(palette.card.color)
        } header: {
            sectionHeader(localized("Direct addresses"))
        }
    }

    private func computerUseSection(_ info: SettingsComputerUseReadinessInfo) -> some View {
        Section {
            VStack(alignment: .leading, spacing: 8) {
                Text(info.summary)
                    .font(.subheadline)
                    .foregroundStyle(palette.foreground.color)
                if !info.steps.isEmpty {
                    Button {
                        showComputerUseAdvanced.toggle()
                    } label: {
                        Text(showComputerUseAdvanced ? localized("Hide advanced") : localized("Advanced"))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                    }
                    .buttonStyle(.settingsRowAction)
                    if showComputerUseAdvanced {
                        ForEach(Array(info.steps.enumerated()), id: \.offset) { idx, step in
                            Text("\(idx + 1). \(step)")
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        Text(localized("Permissions must be granted on this host's desktop."))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                if let error = info.error {
                    Text(error)
                        .font(.caption)
                        .foregroundStyle(palette.danger.color)
                }
            }
            .padding(.vertical, 4)
            .listRowBackground(palette.card.color)
        } header: {
            sectionHeader(localized("Computer use"))
        }
    }

    private var serverControlsSection: some View {
        Section {
            ForEach(model.serverControlEntries, id: \.route) { item in
                Button {
                    model.openServerControl(item.route)
                } label: {
                    HStack(spacing: 12) {
                        Image(systemName: item.symbol)
                            .font(.body)
                            .foregroundStyle(palette.icon.color)
                            .frame(width: 24)
                            .accessibilityHidden(true)
                        Text(item.route.localizedTitle(locale: effectiveLocale))
                            .font(.body)
                            .foregroundStyle(palette.foreground.color)
                        Spacer()
                        Image(systemName: "chevron.right")
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .accessibilityHidden(true)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .listRowBackground(palette.card.color)
            }
        } header: {
            sectionHeader(localized("Host controls"))
        }
    }

    private var routesSection: some View {
        Section {
            if !model.permissionScopes.isEmpty {
                DisclosureGroup(localized("Your permissions"), isExpanded: $showPermissions) {
                    ForEach(model.permissionScopes) { scope in
                        HStack {
                            Text(scope.label)
                                .font(.subheadline)
                                .foregroundStyle(palette.foreground.color)
                            Spacer()
                            Text(scope.granted ? localized("Allowed") : localized("Not granted"))
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                }
                .listRowBackground(palette.card.color)
            }
            ForEach(model.routes) { route in
                HStack(spacing: 16) {
                    Image(systemName: route.symbol)
                        .font(.body)
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 24)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 8) {
                            Text(route.label)
                                .font(.body)
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                            if route.inUse {
                                Text(localized("In use"))
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(palette.statusOnline.color)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(palette.statusOnline.color.opacity(0.14), in: Capsule())
                            }
                        }
                        if let address = route.address {
                            Text(address)
                                .font(.subheadline)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                        }
                    }
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(route.accessibilityLabel)
                .listRowBackground(palette.card.color)
            }
            if model.showsAddRoute {
                SettingsMachineActionRow(
                    title: model.addRouteTitle,
                    systemImage: "plus",
                    accessibilityLabel: model.addRouteTitle,
                    action: model.addRoute
                )
                .listRowBackground(palette.card.color)
            }
        } header: {
            sectionHeader(localized("Routes"))
        }
    }

    private var promptPresented: Binding<Bool> {
        Binding(get: { model.removePrompt != nil }, set: { if !$0 { model.cancelRemove() } })
    }

    private var setAsHubPresented: Binding<Bool> {
        Binding(get: { model.setAsHubPrompt != nil }, set: { if !$0 { model.cancelSetAsHub() } })
    }
}
