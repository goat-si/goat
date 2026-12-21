import SwiftUI

struct UsageLimitsPane: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var viewModel: UsageViewModel
    var onOpenUsageAccount: (SettingsRouteRequest) -> Void
    var canOpenUsageAccount: () -> Bool
    @State private var pendingCredit: UsageLimitAccount?
    @State private var showEmptyPeers = false

    var body: some View {
        // Freshness and countdowns move with the minute, as RN useNowMinuteMs (UsageLimitsSection.tsx:323).
        TimelineView(.everyMinute) { _ in
            pane
        }
    }

    @ViewBuilder
    private var pane: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let accounts = viewModel.limitAccounts
        let emptyPeers = viewModel.emptyLimitPeers
        Group {
            if let message = viewModel.limitsMessage, accounts.isEmpty, viewModel.visibleLimitPeers.isEmpty, emptyPeers.isEmpty {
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
                    if let message = viewModel.limitsMessage, accounts.isEmpty, viewModel.visibleLimitPeers.isEmpty {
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
                    ForEach(viewModel.visibleLimitPeers) { peer in
                        Section {
                            let readings = (viewModel.snapshot.peerLimits[peer.id] ?? []).map { freshUsageAccount($0, now: viewModel.currentTime) }
                            if !peer.online || readings.isEmpty {
                                Text(peer.online ? "No reading" : "Offline")
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .listRowBackground(palette.card.color)
                            }
                            ForEach(readings) { account in
                                if !peer.online && !account.windows.isEmpty {
                                    Text("Last known limits")
                                        .foregroundStyle(palette.foregroundMuted.color)
                                        .listRowBackground(palette.card.color)
                                }
                                limitRow(account)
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
                            Text(status)
                                .foregroundStyle(palette.foreground.color)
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
            pendingCredit?.resetCredits.map { UsageResetCreditChoice.banked(count: $0.availableCount, expiresIn: $0.expiresIn).confirmTitle } ?? "Use a reset credit?",
            isPresented: Binding(get: { pendingCredit != nil }, set: { if !$0 { pendingCredit = nil } }),
            titleVisibility: .visible
        ) {
            Button("Use credit", role: nil) {
                guard let account = pendingCredit else { return }
                pendingCredit = nil
                Task { await viewModel.redeemResetCredit(accountID: account.id) }
            }
            Button("Cancel", role: .cancel) { pendingCredit = nil }
        } message: {
            if let credits = pendingCredit?.resetCredits {
                Text(UsageResetCreditChoice.banked(count: credits.availableCount, expiresIn: credits.expiresIn).confirmDescription)
            }
        }
    }

    private func limitRow(_ account: UsageLimitAccount) -> some View {
        let displayName = account.name.contains("@") ? UsageFormatting.maskedAccount(account.name) : account.name
        return VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(displayName)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                Text(account.status.label)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(statusColor(account.status))
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(palette.screen.color)
                    .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
            }
            if let detail = detailLine(account) {
                Text(detail)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if account.zeroSpendCap == true {
                Text("Monthly spend: $0 cap")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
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
            parts.append("Also via \(account.alsoVia.joined(separator: ", "))")
        }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    @ViewBuilder
    private func resetCredits(_ account: UsageLimitAccount, _ credits: UsageResetCredits) -> some View {
        let choice = UsageResetCreditChoice.banked(count: credits.availableCount, expiresIn: credits.expiresIn)
        UsageResetCreditsRow(
            summary: choice.summary,
            actionLabel: credits.showsAction ? (viewModel.resettingAccountID == account.id ? "Using…" : choice.actionLabel) : nil,
            actionDisabled: credits.actionDisabled(busy: viewModel.resettingAccountID != nil),
            canManage: credits.canManage
        ) { pendingCredit = account }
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
    var account: UsageLimitAccount
    var now: Date
    var selectedWindow: UsageLimitWindow?
    var creditStatus: String?
    var redeeming: Bool
    var onRedeem: () -> Void
    @State private var revealed = false
    @State private var confirmingCredit = false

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
                    .accessibilityLabel(revealed ? "Hide account email" : "Reveal account email")
                    .listRowBackground(palette.card.color)
                }
                if let plan = account.plan {
                    Text(plan)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.card.color)
                }
                if account.zeroSpendCap == true {
                    Text("Monthly spend: $0 cap")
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
                            Text("Resets \(resetsAt.formatted(date: .abbreviated, time: .shortened))")
                        }
                        if let pace = window.evenPaceRemaining(now: now) {
                            Text("Even pace: \(pace)% left by now")
                        }
                        if let restored = window.restoresPercent, restored > 0 {
                            Text("Restores \(String(format: "%g", restored))% of the pool")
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
                Text(account.signedInLabels.isEmpty ? "Source" : "Signed in")
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textCase(nil)
            }
            if let credits = account.resetCredits {
                Section {
                    let choice = UsageResetCreditChoice.banked(count: credits.availableCount, expiresIn: credits.expiresIn)
                    Text(choice.summary)
                        .listRowBackground(palette.card.color)
                    if credits.showsAction {
                        Button(redeeming ? "Using…" : choice.actionLabel) { confirmingCredit = true }
                            .disabled(credits.actionDisabled(busy: redeeming))
                            .listRowBackground(palette.card.color)
                    }
                    // UsageLimitsSection.tsx:305-309.
                    if !credits.canManage {
                        Text("This connection cannot manage provider accounts.")
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .listRowBackground(palette.card.color)
                    }
                    if let creditStatus {
                        Text(creditStatus)
                            .listRowBackground(palette.card.color)
                    }
                } header: {
                    Text("Reset credits")
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textCase(nil)
                }
            }
        }
        .navigationTitle("Account")
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .scrollContentBackground(.hidden)
        .background(palette.screen.color)
        .alert("Use a reset credit?", isPresented: $confirmingCredit) {
            Button("Use credit", action: onRedeem)
            Button("Cancel", role: .cancel) {}
        }
    }
}

/// Reset credits for one limit account (RN UsageLimitsSection.tsx:280-308): the summary, the Use action when the
/// account can spend one, and the manage note.
struct UsageResetCreditsRow: View {
    @Environment(\.goatPalette) private var palette
    let summary: String
    /// Nil hides the button.
    let actionLabel: String?
    let actionDisabled: Bool
    let canManage: Bool
    let use: () -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Reset credits")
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
                Text("This connection cannot manage provider accounts.")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        // Text shares the row with the button: only the button acts (pass-12, RN runs only the pressed control).
        .buttonStyle(.settingsRowAction)
    }
}
