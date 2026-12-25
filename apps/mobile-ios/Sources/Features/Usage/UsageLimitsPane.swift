import SwiftUI

struct UsageLimitsPane: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.scenePhase) private var scenePhase
    @Bindable var viewModel: UsageViewModel
    var fleetLimits: UsageFleetLimitsFeed?
    var onOpenUsageAccount: (SettingsRouteRequest) -> Void
    var canOpenUsageAccount: () -> Bool
    @State private var pendingCredit: (account: UsageLimitAccount, option: UsageResetCreditOption?)?
    @State private var showEmptyPeers = false

    var body: some View {
        // Freshness and countdowns move with the minute, as RN useNowMinuteMs (UsageLimitsSection.tsx:323).
        TimelineView(.everyMinute) { _ in
            pane
        }
        .task(id: followedHosts) { await fleetLimits?.follow(hosts: followedHosts) }
    }

    /// RN reads the feed only while Usage is focused and the app is active (UsageRouteScreen.tsx:177-179).
    private var followedHosts: [String] { scenePhase == .background ? [] : viewModel.fleetLimitHosts }

    @ViewBuilder
    private var pane: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let accounts = viewModel.limitAccounts
        let sections = viewModel.peerLimitSections(fleetLimits)
        // A picked machine always has its own section; without a pick, machines that report nothing share one row.
        let shownPeers = sections.filter { viewModel.selectedPeer != nil || !$0.readings.isEmpty }
        let emptyPeers = viewModel.selectedPeer == nil ? sections.filter(\.readings.isEmpty).map(\.peer) : []
        Group {
            if let message = viewModel.limitsMessage, accounts.isEmpty, shownPeers.isEmpty, emptyPeers.isEmpty, viewModel.limitsRefreshFailedLabels.isEmpty {
                ScrollView {
                    VStack(spacing: 24) {
                        UsageTabPicker(viewModel: viewModel)
                        Text(message)
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .multilineTextAlignment(.center)
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 48)
                    }
                    .padding(.horizontal, 20)
                    .padding(.top, 16)
                }
            } else {
                List {
                    Section {
                        UsageTabPicker(viewModel: viewModel)
                            .listRowInsets(EdgeInsets(top: 8, leading: 0, bottom: 8, trailing: 0))
                            .listRowBackground(Color.clear)
                    }
                    if let message = viewModel.limitsMessage, accounts.isEmpty, shownPeers.isEmpty {
                        Section {
                            Text(message)
                                .font(GoatTokens.Typography.body)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .multilineTextAlignment(.center)
                                .frame(maxWidth: .infinity)
                                .padding(.vertical, 20)
                                .listRowBackground(palette.card.color)
                        }
                    }
                    UsageLimitsRefreshNotice(labels: viewModel.limitsRefreshFailedLabels, locale: effectiveLocale)
                    ForEach(accounts) { account in
                        Section {
                            if let action = usageAccountAction(account: account, environmentIDs: viewModel.selectedEnvironmentIDs.map { $0.sorted() }, canOpen: canOpenUsageAccount(), onOpen: onOpenUsageAccount) {
                                Button(action: action) {
                                    limitRow(account)
                                }
                                .buttonStyle(.plain)
                                .listRowBackground(palette.card.color)
                            } else {
                                limitRow(account)
                                    .listRowBackground(palette.card.color)
                            }
                            if let credits = account.resetCredits {
                                resetCredits(account, credits)
                                    .listRowBackground(palette.card.color)
                            }
                        } header: {
                            HStack(spacing: 6) {
                                GoatProviderGlyph(provider: account.provider.rawValue, size: 14)
                                Text(account.provider.label)
                                    .font(.footnote.weight(.medium))
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                            .textCase(nil)
                        }
                    }
                    // RN UsagePeerLimits.tsx:13-74: peer readings are read-only and remain under their machine.
                    ForEach(shownPeers) { section in
                        let peer = section.peer
                        Section {
                            let readings = section.readings
                            if !peer.online || readings.isEmpty {
                                Text(peer.online ? GoatL10n.sourceText("No reading") : GoatL10n.sourceText("Offline"))
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .listRowBackground(palette.card.color)
                            }
                            ForEach(readings) { reading in
                                let showsLastKnown = reading.isLastKnown && !reading.account.windows.isEmpty
                                if showsLastKnown {
                                    Text(GoatL10n.sourceText("Last known limits"))
                                        .foregroundStyle(palette.foregroundMuted.color)
                                        .listRowBackground(palette.card.color)
                                }
                                limitRow(reading.account, showsStatus: !showsLastKnown)
                                    .listRowBackground(palette.card.color)
                            }
                        } header: {
                            Text(peer.name.isEmpty ? peer.id : peer.name)
                                .font(.footnote.weight(.medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .textCase(nil)
                        }
                    }
                    if !emptyPeers.isEmpty {
                        Section {
                            DisclosureGroup(isExpanded: $showEmptyPeers) {
                                ForEach(emptyPeers) { peer in
                                    HStack(spacing: 8) {
                                        Text(peer.name.isEmpty ? peer.id : peer.name)
                                            .font(.subheadline)
                                            .foregroundStyle(palette.foreground.color)
                                        Spacer()
                                        Text(peer.online
                                            ? UsageFormatting.noReadingLabel(locale: effectiveLocale)
                                            : GoatL10n.string(.commonOffline, locale: effectiveLocale))
                                            .font(GoatTokens.Typography.caption)
                                            .foregroundStyle(palette.foregroundMuted.color)
                                    }
                                    .listRowBackground(palette.card.color)
                                }
                            } label: {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(UsageFormatting.emptyLimitPeersSummary(peers: emptyPeers, locale: effectiveLocale))
                                        .font(.subheadline.weight(.medium))
                                        .foregroundStyle(palette.foreground.color)
                                    Text(UsageFormatting.emptyLimitPeersDetail(peers: emptyPeers, locale: effectiveLocale))
                                        .font(GoatTokens.Typography.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                            }
                            .listRowBackground(palette.card.color)
                        }
                    }
                    if let status = viewModel.resetCreditStatus {
                        Section {
                            HStack(alignment: .top, spacing: 10) {
                                Text(viewModel.resetCreditResult.map { UsageFormatting.resetCreditFeedback($0, locale: effectiveLocale) }
                                     ?? UsageFormatting.resetCreditError(status, locale: effectiveLocale))
                                    .font(GoatTokens.Typography.body)
                                    .foregroundStyle(viewModel.resetCreditIsError ? palette.danger.color : palette.foreground.color)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                Button {
                                    viewModel.dismissResetCreditStatus()
                                } label: {
                                    Image(systemName: "xmark")
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel(GoatL10n.sourceText("Dismiss notice", ko: "알림 닫기", locale: effectiveLocale))
                            }
                            .listRowBackground(palette.card.color)
                        }
                    }
                }
                #if os(iOS)
                .listStyle(.insetGrouped)
                #else
                .listStyle(.inset)
                #endif
                .scrollContentBackground(.hidden)
            }
        }
        .background(palette.screen.color)
        .refreshable { await viewModel.refresh() }
        .confirmationDialog(
            pendingCredit?.account.resetCredits.map {
                UsageResetCreditChoice.banked(count: $0.availableCount, expiresIn: $0.expiresIn, locale: effectiveLocale).confirmTitle
            } ?? (GoatL10n.sourceText("Use a reset credit?", ko: "초기화 크레딧을 사용할까요?", locale: effectiveLocale)),
            isPresented: Binding(get: { pendingCredit != nil }, set: { if !$0 { pendingCredit = nil } }),
            titleVisibility: .visible
        ) {
            Button(GoatL10n.sourceText("Use credit", ko: "크레딧 사용", locale: effectiveLocale), role: nil) {
                guard let pending = pendingCredit else { return }
                pendingCredit = nil
                let targetAccountID = pending.account.resetCredits?.providerInstanceID ?? pending.account.id
                let envID = pending.account.resetCredits?.environmentID
                let creditID = pending.option?.creditID ?? pending.account.resetCredits?.nextCreditID
                Task {
                    await viewModel.redeemResetCredit(
                        accountID: targetAccountID,
                        environmentID: envID,
                        creditID: creditID,
                        locale: effectiveLocale
                    )
                }
            }
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) { pendingCredit = nil }
        } message: {
            if let pending = pendingCredit, let credits = pending.account.resetCredits {
                Text(pending.option?.displayDescription(locale: effectiveLocale) ?? UsageResetCreditChoice.banked(count: credits.availableCount, expiresIn: credits.expiresIn, locale: effectiveLocale).confirmDescription)
            }
        }
    }

    private func limitRow(_ account: UsageLimitAccount, showsStatus: Bool = true) -> some View {
        let displayName = account.name.contains("@") ? UsageFormatting.maskedAccount(account.name) : account.name
        return VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(displayName)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                if showsStatus {
                    Text(account.status.label)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(statusColor(account.status))
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(palette.screen.color)
                        .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                }
            }
            if let detail = detailLine(account) {
                Text(detail)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if account.zeroSpendCap == true {
                Text(GoatL10n.sourceText("Monthly spend: $0 cap"))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if let reason = account.unreadableReason {
                Text(UsageFormatting.unreadableLimits(reason, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.warning.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            ForEach(account.windows) { window in
                let remaining = UsageFormatting.percentLeft(usedPercent: window.usedPercent)
                let fillInk: Color = remaining <= 10
                    ? palette.danger.color
                    : remaining <= 30
                        ? palette.warning.color
                        : usageProviderInk(account.provider, palette: palette)
                HStack {
                    Text(window.label)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    Spacer()
                    Text(UsageFormatting.percentLeftLabel(remaining))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foreground.color)
                        .monospacedDigit()
                    if let resetsAt = window.resetsAt {
                        let delay = resetsAt.timeIntervalSince(viewModel.currentTime) * 1000
                        if let suffix = UsageFormatting.quotaResetSuffix(delayMs: delay) {
                            Text(suffix)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                }
                .accessibilityLabel("\(window.label) \(UsageFormatting.percentLeftLabel(remaining))")
                GeometryReader { geometry in
                    ZStack(alignment: .leading) {
                        Capsule().fill(palette.foregroundMuted.color.opacity(0.15))
                            .frame(height: 6)
                        Capsule().fill(fillInk)
                            .frame(width: geometry.size.width * CGFloat(remaining) / 100, height: 6)
                        if let pace = window.evenPaceRemaining(now: viewModel.currentTime) {
                            Rectangle().fill(palette.foreground.color)
                                .frame(width: 2, height: 10)
                                .offset(x: min(max(0, geometry.size.width * CGFloat(pace) / 100 - 1), max(0, geometry.size.width - 2)))
                        }
                    }
                    .frame(height: 10)
                }
                .frame(height: 10)
            }
        }
        .padding(.vertical, 4)
    }

    private func detailLine(_ account: UsageLimitAccount) -> String? {
        var parts: [String] = []
        if let plan = account.plan { parts.append(plan) }
        if account.status == .blocked {
            if let releaseAt = account.releaseAt {
                parts.append(UsageFormatting.freesIn(durationMs: releaseAt.timeIntervalSince(viewModel.currentTime) * 1000))
            } else {
                parts.append(UsageFormatting.freesIn(releaseAt: nil))
            }
        }
        if let note = account.note { parts.append(note) }
        if !account.alsoVia.isEmpty {
            parts.append(GoatL10n.sourceText("Also via \(account.alsoVia.joined(separator: ", "))"))
        }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    @ViewBuilder
    private func resetCredits(_ account: UsageLimitAccount, _ credits: UsageResetCredits) -> some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let choice = UsageResetCreditChoice.banked(count: credits.availableCount, expiresIn: credits.expiresIn, locale: effectiveLocale)
        let targetID = credits.providerInstanceID ?? account.id
        let isBusy = viewModel.resettingAccountID == account.id || viewModel.resettingAccountID == targetID
        let primaryOption = credits.options.first(where: { $0.availableCount > 0 }) ?? credits.options.first
        UsageResetCreditsRow(
            title: GoatL10n.sourceText("Reset credits", ko: "초기화 크레딧", locale: effectiveLocale),
            summary: choice.summary,
            actionLabel: credits.showsAction ? (isBusy ? (GoatL10n.sourceText("Using…", ko: "사용 중…", locale: effectiveLocale)) : choice.actionLabel) : nil,
            actionDisabled: credits.actionDisabled(busy: viewModel.resettingAccountID != nil),
            canManage: credits.canManage,
            cannotManageMessage: GoatL10n.sourceText("This connection cannot manage provider accounts.", ko: "이 연결에서는 프로바이더 계정을 관리할 수 없습니다.", locale: effectiveLocale)
        ) { pendingCredit = (account, primaryOption) }
    }

    private func statusColor(_ status: UsageLimitStatus) -> Color {
        switch status {
        case .blocked: return palette.danger.color
        case .reauth: return palette.warning.color
        case .ready: return palette.foreground.color
        case .unknown, .paused: return palette.foregroundMuted.color
        }
    }
}

struct UsageAccountDetail: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    var account: UsageLimitAccount
    var now: Date
    var selectedWindow: UsageLimitWindow?
    var creditStatus: String?
    var creditIsError: Bool = false
    var redeeming: Bool
    var onRedeem: (String?) -> Void
    @State private var revealed = false
    @State private var confirmingOption: UsageResetCreditOption?
    @State private var confirmingDefaultCredit = false

    var body: some View {
        List {
            Section {
                HStack {
                    GoatProviderGlyph(provider: account.provider.rawValue, size: 24)
                    Text(account.name)
                        .font(.title2.weight(.bold))
                        .foregroundStyle(palette.foreground.color)
                }
                .listRowBackground(palette.card.color)
                if let email = account.email {
                    Button {
                        revealed.toggle()
                    } label: {
                        Text(revealed ? email : UsageFormatting.maskedAccount(email))
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .accessibilityLabel(revealed ? GoatL10n.sourceText("Hide account email") : GoatL10n.sourceText("Reveal account email"))
                    .listRowBackground(palette.card.color)
                }
                if let plan = account.plan {
                    Text(plan)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.card.color)
                }
                if account.zeroSpendCap == true {
                    Text(GoatL10n.sourceText("Monthly spend: $0 cap"))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.card.color)
                }
            }
            if let window = selectedWindow {
                Section {
                    Group {
                        Text(window.label)
                        Text(UsageFormatting.percentLeftLabel(UsageFormatting.percentLeft(usedPercent: window.usedPercent)))
                            .font(.title.bold())
                        if let resetsAt = window.resetsAt {
                            Text(GoatL10n.sourceText("Resets \(UsageFormatting.dateTime(resetsAt, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))"))
                        }
                        if let pace = window.evenPaceRemaining(now: now) {
                            Text(GoatL10n.sourceText("Even pace: \("\(pace)%") left by now"))
                        }
                        if let restored = window.restoresPercent, restored > 0 {
                            Text(GoatL10n.sourceText("Restores \(String(format: "%g%%", restored)) of the pool"))
                        }
                    }
                    .listRowBackground(palette.card.color)
                }
            }
            Section {
                if account.signedInLabels.isEmpty {
                    Text(account.sourceLabel ?? "")
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.card.color)
                } else {
                    ForEach(account.signedInLabels, id: \.self) { label in
                        Text(label)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .listRowBackground(palette.card.color)
                    }
                }
            } header: {
                Text(account.signedInLabels.isEmpty ? GoatL10n.string(forKey: "usage_limits_source", defaultValue: "Source") : GoatL10n.sourceText("Signed in"))
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textCase(nil)
            }
            if let credits = account.resetCredits {
                let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
                Section {
                    let choice = UsageResetCreditChoice.banked(count: credits.availableCount, expiresIn: credits.expiresIn, locale: effectiveLocale)
                    Text(choice.summary)
                        .listRowBackground(palette.card.color)
                    if credits.showsAction {
                        if !credits.options.isEmpty {
                            ForEach(credits.options) { option in
                                Button(redeeming ? (GoatL10n.sourceText("Using…", ko: "사용 중…", locale: effectiveLocale)) : option.displayLabel(locale: effectiveLocale)) {
                                    confirmingOption = option
                                }
                                .disabled(credits.actionDisabled(busy: redeeming) || option.availableCount <= 0)
                                .listRowBackground(palette.card.color)
                            }
                        } else {
                            Button(redeeming ? (GoatL10n.sourceText("Using…", ko: "사용 중…", locale: effectiveLocale)) : choice.actionLabel) { confirmingDefaultCredit = true }
                                .disabled(credits.actionDisabled(busy: redeeming))
                                .listRowBackground(palette.card.color)
                        }
                    }
                    // UsageLimitsSection.tsx:305-309.
                    if !credits.canManage {
                        Text(GoatL10n.sourceText("This connection cannot manage provider accounts.", ko: "이 연결에서는 프로바이더 계정을 관리할 수 없습니다.", locale: effectiveLocale))
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .listRowBackground(palette.card.color)
                    }
                    if let creditStatus {
                        Text(UsageFormatting.resetCreditError(creditStatus, locale: effectiveLocale))
                            .foregroundStyle(creditIsError ? palette.danger.color : palette.foreground.color)
                            .listRowBackground(palette.card.color)
                    }
                } header: {
                    Text(GoatL10n.sourceText("Reset credits", ko: "초기화 크레딧", locale: effectiveLocale))
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textCase(nil)
                }
            }
        }
        .navigationTitle(GoatL10n.sourceText("Account"))
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .scrollContentBackground(.hidden)
        .background(palette.screen.color)
        .alert(
            GoatL10n.sourceText("Use a reset credit?", ko: "초기화 크레딧을 사용할까요?", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
            isPresented: Binding(
                get: { confirmingDefaultCredit || confirmingOption != nil },
                set: { if !$0 { confirmingDefaultCredit = false; confirmingOption = nil } }
            )
        ) {
            Button(GoatL10n.sourceText("Use credit", ko: "크레딧 사용", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) {
                let cid = confirmingOption?.creditID ?? account.resetCredits?.nextCreditID
                confirmingDefaultCredit = false
                confirmingOption = nil
                onRedeem(cid)
            }
            Button(GoatL10n.string(.actionCancel, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), role: .cancel) {
                confirmingDefaultCredit = false
                confirmingOption = nil
            }
        } message: {
            let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
            if let option = confirmingOption {
                Text(option.displayDescription(locale: effectiveLocale))
            } else if let credits = account.resetCredits {
                Text(UsageResetCreditChoice.banked(count: credits.availableCount, expiresIn: credits.expiresIn, locale: effectiveLocale).confirmDescription)
            }
        }
    }
}

/// Reset credits for one limit account (RN UsageLimitsSection.tsx:280-308): the summary, the Use action when the
/// account can spend one, and the manage note.
struct UsageResetCreditsRow: View {
    @Environment(\.goatPalette) private var palette
    var title: String = GoatL10n.sourceText("Reset credits")
    let summary: String
    /// Nil hides the button.
    let actionLabel: String?
    let actionDisabled: Bool
    let canManage: Bool
    var cannotManageMessage: String = GoatL10n.sourceText("This connection cannot manage provider accounts.")
    let use: () -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title)
                .foregroundStyle(palette.foreground.color)
            Text(summary)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            if let actionLabel {
                Button(actionLabel, action: use)
                    .foregroundStyle(palette.foreground.color)
                    .disabled(actionDisabled)
            }
            if !canManage {
                Text(cannotManageMessage)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        // Text shares the row with the button: only the button acts (pass-12, RN runs only the pressed control).
        .buttonStyle(.settingsRowAction)
    }
}

// MARK: - Fleet provider limits (subscribe_fleet_usage)

/// One provider instance's limits on a fleet machine (RN UsagePeerLimits.tsx).
struct UsageFleetProviderReading: Sendable, Equatable, Identifiable {
    var account: UsageLimitAccount
    /// The machine is offline or its last read failed, so these are the last limits it reported.
    var isLastKnown: Bool
    var id: String { account.id }
}

/// Folds `fleet_usage` and `fleet_usage_delta` as packages/goat2-client/src/fleetUsage.ts does: a snapshot replaces
/// everything, a delta applies only at the next seq, and a gap keeps the readings until a new snapshot.
struct UsageFleetUsageFold: Sendable, Equatable {
    private(set) var seq: UInt64 = 0
    private(set) var byNode: [String: [UsageFleetProviderReading]] = [:]
    private(set) var hasSnapshot = false
    private(set) var needsResync = false

    mutating func apply(_ event: LiveFleetUsageSubscriptionEvent) {
        switch event {
        case .snapshot(_, _, let next, let machines):
            byNode = Self.machines(machines)
            (seq, hasSnapshot, needsResync) = (next, true, false)
        case .delta(_, _, let next, let updated, let removed):
            if needsResync || (hasSnapshot && next <= seq) { return }
            guard hasSnapshot, next == seq + 1 else {
                needsResync = true
                return
            }
            byNode.merge(Self.machines(updated)) { _, new in new }
            for node in removed { byNode[node] = nil }
            seq = next
        }
    }

    private static func machines(_ json: String) -> [String: [UsageFleetProviderReading]] {
        let rows = (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [[String: Any]] ?? []
        var result: [String: [UsageFleetProviderReading]] = [:]
        for row in rows {
            guard let node = (row["machine"] as? [String: Any])?["nodeId"] as? String, !node.isEmpty else { continue }
            let online = row["state"] as? String == "online"
            result[node] = (row["providers"] as? [[String: Any]] ?? []).compactMap { reading($0, machineOnline: online) }
        }
        return result
    }

    private static func reading(_ row: [String: Any], machineOnline: Bool) -> UsageFleetProviderReading? {
        guard let instance = row["instanceId"] as? String, let driver = row["driver"] as? String,
              let usage = row["usage"] as? [String: Any], usage["providerInstanceId"] as? String == instance else { return nil }
        let windows = (usage["windows"] as? [[String: Any]] ?? []).compactMap(window)
        let exhausted = windows.filter { $0.exhausted ?? ($0.usedPercent >= 100) }
        let kind = LiveGoatCoreClient.mapUsageProviderKind(driver)
        let account = UsageLimitAccount(
            id: instance,
            // RN names an unknown driver as the host does and draws it in the Codex color.
            provider: kind ?? .codex,
            name: kind?.label ?? driver,
            status: windows.isEmpty ? .unknown : exhausted.isEmpty ? .ready : .blocked,
            releaseAt: exhausted.contains { $0.resetsAt == nil } ? nil : exhausted.compactMap(\.resetsAt).max(),
            note: (usage["accountLabel"] as? String).map(UsageFormatting.maskedAccount),
            windows: windows,
            checkedAt: RFC3339FastParser.parseDate(usage["checkedAt"] as? String),
            unreadableReason: windows.isEmpty ? (usage["statusDetail"] as? String)?.trimmedNonEmpty : nil
        )
        return UsageFleetProviderReading(account: account, isLastKnown: !machineOnline || usage["status"] is String)
    }

    /// packages/usage-model/src/v1Bridge.ts:64-104.
    private static func window(_ row: [String: Any]) -> UsageLimitWindow? {
        func text(_ key: String) -> String? {
            let value = (row[key] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            return value?.isEmpty == false ? value : nil
        }
        guard let id = text("id"), let label = text("label"),
              let used = (row["usedPercent"] as? NSNumber)?.doubleValue, used.isFinite else { return nil }
        return UsageLimitWindow(
            id: id, label: label, usedPercent: min(100, max(0, used)),
            resetsAt: RFC3339FastParser.parseDate(row["resetsAt"] as? String),
            windowDurationMins: (row["windowDurationMins"] as? NSNumber)?.doubleValue,
            kind: row["kind"] as? String,
            observedAt: RFC3339FastParser.parseDate(row["observedAt"] as? String),
            exhausted: row["exhausted"] as? Bool
        )
    }
}

/// Follows `subscribe_fleet_usage` on every paired host that relays a visible peer, while Limits is on screen
/// (RN UsageRouteScreen.tsx:177-179, state/fleetUsage.ts).
@Observable @MainActor
final class UsageFleetLimitsFeed {
    private(set) var readingsByHost: [String: [String: [UsageFleetProviderReading]]] = [:]
    @ObservationIgnored private let subscribe: @MainActor (String) -> AsyncStream<LiveFleetUsageSubscriptionEvent>
    /// The host's current socket, or nil while it is not connected.
    @ObservationIgnored private let socket: @MainActor (String) async -> String?
    @ObservationIgnored private let center: NotificationCenter
    @ObservationIgnored private var socketByHost: [String: String] = [:]
    @ObservationIgnored private var retries: [String: Int] = [:]

    init(
        subscribe: @escaping @MainActor (String) -> AsyncStream<LiveFleetUsageSubscriptionEvent>,
        socket: @escaping @MainActor (String) async -> String?,
        center: NotificationCenter = .default
    ) {
        self.subscribe = subscribe
        self.socket = socket
        self.center = center
    }

    static func live(_ client: any GoatCoreClientProtocol) -> UsageFleetLimitsFeed? {
        guard let source = client as? any GoatLiveSubscriptionsClientProtocol else { return nil }
        return UsageFleetLimitsFeed(
            subscribe: { source.subscribeFleetUsage(environmentID: $0) },
            socket: { host in
                guard let live = try? await mobileLiveClient(client) else { return nil }
                return try? live.requireAttachedSocket(for: host)
            }
        )
    }

    func readings(for peer: UsagePeer) -> [UsageFleetProviderReading] {
        readingsByHost[peer.viaEnvironmentID]?[peer.id] ?? []
    }

    /// Runs until the calling task is cancelled.
    func follow(hosts: [String]) async {
        for host in readingsByHost.keys where !hosts.contains(host) { forget(host) }
        await withTaskGroup(of: Void.self) { group in
            for host in hosts { group.addTask { await self.follow(host) } }
        }
    }

    private func follow(_ host: String) async {
        while !Task.isCancelled {
            let current = await socket(host)
            // Readings from an earlier connection are cleared before the next one answers.
            if current != socketByHost[host] { forget(host) }
            socketByHost[host] = current
            await withTaskGroup(of: Void.self) { group in
                if current != nil { group.addTask { await self.consume(host) } }
                // The hub does not end a stream whose socket was replaced, so the connection is watched here.
                group.addTask { await self.waitForSocketChange(host, from: current) }
                await group.next()
                group.cancelAll()
            }
            guard !Task.isCancelled, await socket(host) == current else { continue }
            let retry = retries[host, default: 0]
            retries[host] = retry + 1
            try? await Task.sleep(for: .milliseconds(min(30_000, 100 << min(retry, 9))))
        }
    }

    private func consume(_ host: String) async {
        var fold = UsageFleetUsageFold()
        for await event in subscribe(host) {
            if Task.isCancelled { continue }
            fold.apply(event)
            if fold.needsResync {
                // Cancelling this child task ends the stream, which sends `unsubscribe`; the caller subscribes again.
                withUnsafeCurrentTask { $0?.cancel() }
                continue
            }
            retries[host] = 0
            readingsByHost[host] = fold.byNode
        }
    }

    private func waitForSocketChange(_ host: String, from current: String?) async {
        let center = center
        let changes = AsyncStream<Void>(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let observer = UsageNotificationToken(center.addObserver(
                forName: .goatLiveWorkspaceDidChange, object: nil, queue: nil
            ) { _ in continuation.yield() })
            continuation.onTermination = { _ in center.removeObserver(observer.value) }
            // Checks once after registering, so a change made in between is not lost.
            continuation.yield()
        }
        for await _ in changes where await socket(host) != current { return }
    }

    private func forget(_ host: String) {
        readingsByHost[host] = nil
        socketByHost[host] = nil
        retries[host] = nil
    }
}

private struct UsageNotificationToken: @unchecked Sendable {
    let value: any NSObjectProtocol
    init(_ value: any NSObjectProtocol) { self.value = value }
}

/// A fleet machine's section on Limits.
struct UsagePeerLimitSection: Equatable, Identifiable {
    var peer: UsagePeer
    var readings: [UsageFleetProviderReading]
    var id: String { peer.id }
}

extension UsageViewModel {
    /// The fleet machines the current filter shows: the picked one, or all of them without a filter.
    var limitPeersInScope: [UsagePeer] {
        if let selectedPeer { return [selectedPeer] }
        return selectedEnvironmentIDs == nil ? snapshot.peers : []
    }

    /// The paired hosts that relay those machines.
    var fleetLimitHosts: [String] {
        Set(limitPeersInScope.map(\.viaEnvironmentID)).filter { !$0.isEmpty }.sorted()
    }

    func peerLimitSections(_ feed: UsageFleetLimitsFeed?) -> [UsagePeerLimitSection] {
        limitPeersInScope.map { peer in
            var readings = feed?.readings(for: peer) ?? []
            if readings.isEmpty {
                readings = (snapshot.peerLimits[peer.id] ?? []).map {
                    UsageFleetProviderReading(account: freshUsageAccount($0, now: currentTime), isLastKnown: false)
                }
            }
            if !peer.online { for index in readings.indices { readings[index].isLastKnown = true } }
            return UsagePeerLimitSection(peer: peer, readings: readings)
        }
    }
}
