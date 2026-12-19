import SwiftUI

struct UsageLimitsPane: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: UsageViewModel
    var onOpenUsageAccount: (String) -> Void
    @State private var pendingCredit: UsageLimitAccount?

    var body: some View {
        let accounts = viewModel.selectedEnvironments.flatMap(\.limits)
        Group {
            if let message = viewModel.limitsMessage, accounts.isEmpty {
                Text(message)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .padding(.horizontal, 24)
            } else {
                List {
                    ForEach(accounts) { account in
                        Section(account.provider.label) {
                            NavigationLink {
                                UsageAccountDetail(account: account, now: viewModel.now)
                            } label: {
                                limitRow(account)
                            }
                            .simultaneousGesture(TapGesture().onEnded {
                                onOpenUsageAccount(account.id)
                            })
                            if let credits = account.resetCredits {
                                resetCredits(account, credits)
                            }
                        }
                    }
                    if let status = viewModel.resetCreditStatus {
                        Section {
                            Text(status)
                                .foregroundStyle(palette.foreground.color)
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
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(account.name)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                Text(account.status.label)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(statusColor(account.status))
            }
            if let detail = detailLine(account) {
                Text(detail)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            ForEach(account.windows) { window in
                let remaining = UsageFormatting.percentLeft(usedPercent: window.usedPercent)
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
                        let delay = resetsAt.timeIntervalSince(viewModel.now) * 1000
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
                        Capsule().fill(palette.foreground.color)
                            .frame(width: geometry.size.width * CGFloat(remaining) / 100)
                        if let pace = window.evenPaceRemaining(now: viewModel.now) {
                            Rectangle().fill(palette.foreground.color)
                                .frame(width: 2, height: 12)
                                .offset(x: min(max(0, geometry.size.width * CGFloat(pace) / 100 - 1), max(0, geometry.size.width - 2)))
                        }
                    }
                }
                .frame(height: 6)
            }
        }
        .padding(.vertical, 4)
    }

    private func detailLine(_ account: UsageLimitAccount) -> String? {
        var parts: [String] = []
        if let plan = account.plan { parts.append(plan) }
        if account.status == .blocked {
            if let releaseAt = account.releaseAt {
                parts.append(UsageFormatting.freesIn(durationMs: releaseAt.timeIntervalSince(viewModel.now) * 1000))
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
        VStack(alignment: .leading, spacing: 6) {
            Text("Reset credits")
                .foregroundStyle(palette.foreground.color)
            Text(choice.summary)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            if credits.canManage {
                Button(viewModel.resettingAccountID == account.id ? "Using…" : choice.actionLabel) { pendingCredit = account }
                    .foregroundStyle(palette.foreground.color)
                    .disabled(viewModel.resettingAccountID != nil)
            } else {
                Text("This connection cannot manage provider accounts.")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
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
    @State private var revealed = false

    var body: some View {
        List {
            Section {
                Text(account.name)
                    .font(.title2.weight(.bold))
                    .foregroundStyle(palette.foreground.color)
                if let email = account.email {
                    Button {
                        revealed.toggle()
                    } label: {
                        Text(revealed ? email : UsageFormatting.maskedAccount(email))
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .accessibilityLabel(revealed ? "Hide account email" : "Reveal account email")
                }
                if let plan = account.plan {
                    Text(plan)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            if let window = account.windows.first {
                Section {
                    Text(window.label)
                    Text(UsageFormatting.percentLeftLabel(UsageFormatting.percentLeft(usedPercent: window.usedPercent)))
                        .font(.title.bold())
                    if let resetsAt = window.resetsAt {
                        Text("Resets \(resetsAt.formatted(date: .abbreviated, time: .shortened))")
                    }
                    if let pace = window.evenPaceRemaining(now: now) {
                        Text("Even pace: \(pace)% left by now")
                    }
                }
            }
            Section(account.signedInLabels.isEmpty ? "Source" : "Signed in") {
                if account.signedInLabels.isEmpty {
                    Text(account.sourceLabel ?? "")
                        .foregroundStyle(palette.foregroundMuted.color)
                } else {
                    ForEach(account.signedInLabels, id: \.self) { label in
                        Text(label)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
            }
        }
        .navigationTitle("Account")
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .scrollContentBackground(.hidden)
        .background(palette.screen.color)
    }
}
