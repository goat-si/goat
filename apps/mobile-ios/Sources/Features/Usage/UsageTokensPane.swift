import SwiftUI

struct UsageTokensPane: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var viewModel: UsageViewModel
    var onSelectMachine: (UsageMachineLedgerRow) -> Void
    var onManageChatGPTUsage: () -> Void

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        List {
            Section {
                UsageTabPicker(viewModel: viewModel)
                    .listRowInsets(EdgeInsets(top: 8, leading: 0, bottom: 8, trailing: 0))
                    .listRowBackground(Color.clear)
            }
            Section {
                controls
                    .listRowInsets(EdgeInsets(top: 8, leading: 0, bottom: 8, trailing: 0))
                    .listRowBackground(Color.clear)
            }
            if viewModel.allMachinesSelected {
                if let notice = viewModel.fleetLedgerNotice {
                    Section {
                        Text(notice)
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .listRowBackground(palette.card.color)
                    }
                }
            }
            switch viewModel.tokensPhase {
            case .loading(let message), .message(let message):
                Section {
                    Text(message)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(maxWidth: .infinity)
                        .multilineTextAlignment(.center)
                        .padding(.vertical, 48)
                        .listRowBackground(Color.clear)
                }
            case .diagnostics(let lines):
                Section {
                    ForEach(lines, id: \.self) { line in
                        Text(line)
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .frame(maxWidth: .infinity)
                            .multilineTextAlignment(.center)
                            .listRowBackground(palette.card.color)
                    }
                }
            case .content:
                if !viewModel.allMachinesSelected || viewModel.snapshot.fleetTotals != nil {
                    content
                }
            }
            if viewModel.allMachinesSelected {
                if !viewModel.snapshot.fleetLedgerMachines.isEmpty {
                    Section {
                        ForEach(viewModel.snapshot.fleetLedgerMachines) { machine in
                            Button {
                                onSelectMachine(machine)
                            } label: {
                                HStack {
                                    VStack(alignment: .leading) {
                                        Text(machine.name.isEmpty ? machine.id : machine.name)
                                            .foregroundStyle(palette.foreground.color)
                                        if let totals = machine.totals {
                                            Text(viewModel.metric == .tokens
                                                ? UsageFormatting.formatUsd(totals.costUsd)
                                                : GoatL10n.sourceText("\(UsageFormatting.formatTokens(totals.totalTokens)) tokens"))
                                                .font(GoatTokens.Typography.caption)
                                                .foregroundStyle(palette.foregroundMuted.color)
                                        } else {
                                            Text(machine.status == .unsupported
                                                ? GoatL10n.sourceText("Runs an older build that doesn't share its usage")
                                                : GoatL10n.sourceText("Didn't answer: it may be offline or asleep"))
                                                .font(GoatTokens.Typography.caption)
                                                .foregroundStyle(palette.foregroundMuted.color)
                                        }
                                    }
                                    Spacer()
                                    if let totals = machine.totals {
                                        Text(viewModel.metric == .tokens
                                            ? UsageFormatting.formatTokens(totals.totalTokens)
                                            : UsageFormatting.formatUsd(totals.costUsd))
                                            .foregroundStyle(palette.foreground.color)
                                            .monospacedDigit()
                                    }
                                    Image(systemName: "chevron.right")
                                        .font(.footnote.weight(.semibold))
                                        .foregroundStyle(palette.iconMuted.color)
                                }
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .listRowBackground(palette.card.color)
                            .accessibilityLabel(GoatL10n.sourceText("Show usage of: \(machine.name.isEmpty ? machine.id : machine.name)"))
                        }
                    } header: {
                        Text(GoatL10n.sourceText("By machine"))
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .textCase(nil)
                    } footer: {
                        if viewModel.snapshot.fleetOmittedMachines > 0 {
                            Text(UsageFormatting.omittedMachinesNotice(
                                count: viewModel.snapshot.fleetOmittedMachines,
                                locale: effectiveLocale
                            ))
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .monospacedDigit()
                        }
                    }
                } else if viewModel.snapshot.fleetOmittedMachines > 0 {
                    Section {
                        Text(UsageFormatting.omittedMachinesNotice(
                            count: viewModel.snapshot.fleetOmittedMachines,
                            locale: effectiveLocale
                        ))
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .monospacedDigit()
                        .listRowBackground(palette.card.color)
                    }
                }
            }
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        #else
        .listStyle(.inset)
        #endif
        .scrollContentBackground(.hidden)
        .background(palette.screen.color)
        .refreshable { await viewModel.refresh() }
    }

    private var controls: some View {
        // RN UsageRouteScreen.tsx:582-610: Range flex-1 + Metric w-36 side-by-side on iOS.
        HStack(alignment: .center, spacing: 12) {
            if viewModel.showsLiveThreadSnapshots {
                Text(GoatL10n.sourceText("Live thread snapshots"))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                Picker(GoatL10n.sourceText("Range"), selection: Binding(get: { viewModel.range }, set: { viewModel.selectRange($0) })) {
                    ForEach(UsageRange.allCases) { range in
                        Text(range.shortLabel)
                            .tag(range)
                            .accessibilityLabel(range.accessibilityLabel)
                    }
                }
                .pickerStyle(.segmented)
                .accessibilityLabel(GoatL10n.sourceText("Range"))
            }

            Picker(GoatL10n.sourceText("Metric"), selection: Binding(get: { viewModel.metric }, set: { viewModel.selectMetric($0) })) {
                ForEach(UsageChartMetric.allCases) { metric in
                    Text(metric.label).tag(metric)
                }
            }
            .pickerStyle(.segmented)
            .frame(width: 144)
            .accessibilityLabel(GoatL10n.sourceText("Metric"))
        }
    }

    @ViewBuilder
    private var content: some View {
        if !viewModel.chatGPTUsageAccounts.isEmpty {
            Section {
                HStack(spacing: 8) {
                    GoatProviderGlyph(provider: "codex", size: 18)
                    Text(GoatL10n.sourceText("ChatGPT shared usage"))
                        .foregroundStyle(palette.foreground.color)
                    Spacer()
                    Button(GoatL10n.sourceText("Manage usage"), action: onManageChatGPTUsage)
                }
                // Only the button opens ChatGPT; a tap on the label does nothing (ChatGptUsageSummary.tsx:27-44).
                .buttonStyle(.settingsRowAction)
                .listRowBackground(palette.card.color)
                Text(GoatL10n.sourceText("\(viewModel.chatGPTUsageAccounts.joined(separator: ", ")). Open ChatGPT with the account you connected."))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.card.color)
            }
        }
        if viewModel.selectedPeer == nil && !viewModel.snapshot.duplicateSources.isEmpty {
            Section {
                Text(GoatL10n.sourceText("Counted once across environments sharing a transcript directory: \(viewModel.snapshot.duplicateSources.joined(separator: ", "))"))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.card.color)
            }
        }
        if viewModel.selectedPeer == nil && !viewModel.snapshot.sourceMessages.isEmpty {
            Section {
                ForEach(viewModel.snapshot.sourceMessages, id: \.self) { message in
                    Text(message)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.card.color)
                }
            }
        }
        if !viewModel.showsLiveThreadSnapshots {
        Section {
            UsageChartCard(viewModel: viewModel)
                .listRowInsets(EdgeInsets())
                .listRowBackground(Color.clear)
        }
        }
        UsageProvidersSection(viewModel: viewModel)
        UsageTotalsSection(viewModel: viewModel)
        UsageCostSection(viewModel: viewModel)
        UsageModelsSection(viewModel: viewModel)
    }
}

struct UsageCostSection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    var viewModel: UsageViewModel

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let totals = viewModel.merged.totals
        if viewModel.showsCostBreakdown {
            Section {
                let category = totals.categoryCost ?? UsageCategoryCost(unsplit: totals.costUsd)
                if category.input > 0 || category.cacheRead > 0 || category.cacheWrite > 0 || category.output > 0 || category.unsplit >= 0.005 {
                    costRows(GoatL10n.sourceText("By type"), [
                        (GoatL10n.string(forKey: "usage_cost_input", defaultValue: "Input"), category.input),
                        (GoatL10n.string(.usageCacheRead, locale: effectiveLocale), category.cacheRead),
                        (GoatL10n.string(.usageCacheWrite, locale: effectiveLocale), category.cacheWrite),
                        (GoatL10n.sourceText("Output"), category.output),
                        (GoatL10n.sourceText("Other"), category.unsplit >= 0.005 ? category.unsplit : 0),
                    ])
                        .listRowBackground(palette.card.color)
                }
                if let speed = totals.speedCost, speed.fast + speed.ultrafast > 0 {
                    costRows(GoatL10n.sourceText("By speed"), [(GoatL10n.sourceText("Standard"), speed.standard), (GoatL10n.sourceText("Fast"), speed.fast), (GoatL10n.sourceText("Ultrafast"), speed.ultrafast)],
                             aside: GoatL10n.sourceText("\(UsageFormatting.formatUsd(speed.premium)) premium"))
                        .listRowBackground(palette.card.color)
                }
            } header: {
                Text(GoatL10n.string(.usageCost, locale: effectiveLocale))
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textCase(nil)
            }
        }
    }

    private func costRows(_ title: String, _ rows: [(String, Double)], aside: String? = nil) -> some View {
        let visible = rows.enumerated().filter { $0.element.1 > 0 }
        let total = visible.reduce(0.0) { $0 + $1.element.1 }
        let colors = [palette.foreground.color, palette.attention.color, palette.foregroundMuted.color,
                      palette.focus.color, palette.iconMuted.color]
        return VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(title)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                Spacer()
                if let aside {
                    Text(aside)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            GeometryReader { geometry in
                HStack(spacing: 1) {
                    ForEach(visible, id: \.offset) { item in
                        colors[item.offset % colors.count]
                            .frame(width: max(0, geometry.size.width * CGFloat(item.element.1 / total) - 1))
                    }
                }
                .clipShape(Capsule())
            }
            .frame(height: 8)
            SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                ForEach(visible, id: \.offset) { item in
                    HStack(spacing: 6) {
                        Circle()
                            .fill(colors[item.offset % colors.count])
                            .frame(width: 8, height: 8)
                        Text(item.element.0)
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                        Text(UsageFormatting.formatUsd(item.element.1))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .monospacedDigit()
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 6)
                    .background(palette.screen.color)
                    .clipShape(Capsule())
                }
            }
        }
        .padding(.vertical, 4)
    }
}

struct UsageProvidersSection: View {
    @Environment(\.goatPalette) private var palette
    var viewModel: UsageViewModel

    var body: some View {
        let rows = providerRows(viewModel.merged.providers, metric: viewModel.metric)
        if rows.isEmpty {
            EmptyView()
        } else {
            Section {
                ForEach(rows) { row in
                    let share = providerShare(row, providers: rows, metric: viewModel.metric)
                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Circle().fill(usageProviderInk(row.provider, palette: palette)).frame(width: 10, height: 10)
                            Text(row.provider.label)
                                .foregroundStyle(palette.foreground.color)
                            Spacer()
                            Text(viewModel.metric == .cost
                                ? UsageFormatting.formatUsd(row.costUsd)
                                : UsageFormatting.formatTokens(row.totalTokens))
                                .foregroundStyle(palette.foreground.color)
                                .monospacedDigit()
                        }
                        GeometryReader { geometry in
                            Capsule().fill(palette.foregroundMuted.color.opacity(0.15))
                                .overlay(alignment: .leading) {
                                    Capsule().fill(usageProviderInk(row.provider, palette: palette))
                                        .frame(width: geometry.size.width * CGFloat(min(1, max(0, share))))
                                }
                        }.frame(height: 4)
                        Text(viewModel.metric == .cost
                            ? GoatL10n.sourceText("\(UsageFormatting.formatPercent(share)) of cost · \(UsageFormatting.formatTokens(row.totalTokens)) tokens")
                            : GoatL10n.sourceText("\(UsageFormatting.formatPercent(share)) of tokens · \(UsageFormatting.formatUsd(row.costUsd))"))
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .padding(.vertical, 10)
                    .listRowBackground(palette.card.color)
                }
            } header: {
                Text(GoatL10n.sourceText("Providers"))
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textCase(nil)
            }
        }
    }
}

struct UsageTotalsSection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    var viewModel: UsageViewModel

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let totals = viewModel.merged.totals
        let active = viewModel.range == .oneDay ? viewModel.merged.activeHourCount : viewModel.merged.activeDayCount
        let observed = totals.uncachedInputTokens + totals.cachedInputTokens
        let cachedShare = observed == 0 ? 0 : Double(totals.cachedInputTokens) / Double(observed)
        let perPeriod = usageProcessedTokensDetail(tokens: totals.totalTokens, sessions: totals.sessions, activeCount: active,
            isSnapshot: viewModel.showsLiveThreadSnapshots, periodOnly: viewModel.periodOnlyModel != nil,
            isPast24Hours: viewModel.range == .oneDay) ?? ""
        let savingsDetail = totals.costUsd > 0
            ? GoatL10n.sourceText("\(String(format: "%.1f", totals.cacheSavingsUsd / totals.costUsd))x the raw cost")
            : GoatL10n.sourceText("vs full input rates")
        Section {
            totalsGrid([
                (GoatL10n.sourceText("Processed tokens"), UsageFormatting.formatTokens(totals.totalTokens), perPeriod),
                (GoatL10n.string(.usageCacheSavings, locale: effectiveLocale), UsageFormatting.formatUsd(totals.cacheSavingsUsd), savingsDetail),
                (GoatL10n.string(.usageCachedInput, locale: effectiveLocale), UsageFormatting.formatTokens(totals.cachedInputTokens), GoatL10n.sourceText("\(UsageFormatting.formatPercent(cachedShare)) of observed input")),
                (GoatL10n.sourceText("Uncached input"), UsageFormatting.formatTokens(totals.uncachedInputTokens), GoatL10n.sourceText("\(UsageFormatting.formatTokens(totals.cacheCreationTokens)) cache writes")),
                (GoatL10n.sourceText("Output"), UsageFormatting.formatTokens(totals.outputTokens), GoatL10n.sourceText("incl. \(UsageFormatting.formatTokens(totals.reasoningTokens)) reasoning")),
                (GoatL10n.sourceText("Unpriced"), UsageFormatting.formatPercent(totals.unpricedShare), GoatL10n.sourceText("of records, excluded from cost")),
            ])
            .listRowBackground(palette.card.color)
        } header: {
            Text(GoatL10n.sourceText("Totals"))
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .textCase(nil)
        }
    }

    private func totalsGrid(_ rows: [(String, String, String)]) -> some View {
        // RN UsageRouteSections.tsx:422-465: 2-column × 3-row metrics grid with prominent figures.
        LazyVGrid(columns: [GridItem(.flexible(), alignment: .topLeading), GridItem(.flexible(), alignment: .topLeading)], spacing: 14) {
            ForEach(rows, id: \.0) { row in
                VStack(alignment: .leading, spacing: 2) {
                    Text(row.0)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text(row.1)
                        .font(.title3.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .monospacedDigit()
                    if !row.2.isEmpty {
                        Text(row.2)
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(.vertical, 4)
    }
}

struct UsageModelsSection: View {
    @Environment(\.goatPalette) private var palette
    var viewModel: UsageViewModel

    var body: some View {
        let models = viewModel.merged.models.sorted { lhs, rhs in
            let left = viewModel.metric == .cost ? (lhs.costUsd ?? -1) : Double(lhs.totalTokens)
            let right = viewModel.metric == .cost ? (rhs.costUsd ?? -1) : Double(rhs.totalTokens)
            return left > right
        }
        if models.isEmpty {
            EmptyView()
        } else {
            Section {
                ForEach(models) { model in
                    HStack(spacing: 10) {
                        Circle()
                            .fill(usageProviderInk(model.provider, palette: palette))
                            .frame(width: 8, height: 8)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(model.model)
                                .foregroundStyle(palette.foreground.color)
                            Text(modelDetail(model, models: models))
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        Spacer()
                        Text(primary(model))
                            .foregroundStyle(palette.foreground.color)
                            .monospacedDigit()
                    }
                    .listRowBackground(palette.card.color)
                }
            } header: {
                Text(GoatL10n.sourceText("By model"))
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textCase(nil)
            }
        }
    }

    private func modelDetail(_ model: UsageModelRow, models: [UsageModelRow]) -> String {
        let tokenTotal = models.reduce(0) { $0 + $1.totalTokens }
        let costTotal = models.reduce(0.0) { $0 + ($1.costUsd ?? 0) }
        let tokenShare = tokenTotal == 0 ? 0 : Double(model.totalTokens) / Double(tokenTotal)
        let costShare = costTotal == 0 ? 0 : (model.costUsd ?? 0) / costTotal
        if viewModel.metric == .tokens {
            if model.costUsd == nil {
                return GoatL10n.sourceText("\(UsageFormatting.formatPercent(tokenShare)) of tokens · no known rates")
            }
            return GoatL10n.sourceText("\(UsageFormatting.formatPercent(tokenShare)) of tokens · \(UsageFormatting.formatUsd(model.costUsd ?? 0))")
        }
        if model.costUsd == nil {
            return GoatL10n.sourceText("no known rates · \(UsageFormatting.formatTokens(model.totalTokens)) tokens")
        }
        return GoatL10n.sourceText("\(UsageFormatting.formatPercent(costShare)) of cost · \(UsageFormatting.formatTokens(model.totalTokens)) tokens")
    }

    private func primary(_ model: UsageModelRow) -> String {
        if viewModel.metric == .tokens {
            return UsageFormatting.formatTokens(model.totalTokens)
        }
        if let cost = model.costUsd {
            return UsageFormatting.formatUsd(cost)
        }
        return GoatL10n.sourceText("Unpriced")
    }
}
