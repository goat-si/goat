import SwiftUI

/// Bot Home's Primary computer card (RN pool/PoolPrimaryCard.tsx): who answers for the main bot now, whether the primary
/// computer is awake, and the choice of a computer or Auto. Drawn only while the host reports a Pool.
struct GoatBotPoolPrimaryCardView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel
    let brain: GoatBotPoolBrain

    private var copy: GoatBotParityCopy { GoatBotParityCopy(GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) }
    private var machines: [GoatBotPoolMachine] { viewModel.parity.live.machines }
    private var phase: GoatBotPoolPhase { viewModel.parity.poolPhase }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(brain.isAutomaticHub ? copy.automaticHub : copy.primaryTitle)
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, minHeight: GoatBotFullMetrics.homeSectionHeaderHeight, alignment: .bottomLeading)
                .padding(.bottom, 8)
                .padding(.horizontal, 4)
                .accessibilityAddTraits(.isHeader)
            VStack(alignment: .leading, spacing: 0) {
                machineRows
                if !brain.isAutomaticHub {
                    hairline
                    pickerRow
                    if phase == .choosing { choices }
                    phaseStatus
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.vertical, 6)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatBotHomeCard(palette)
            Text(brain.isAutomaticHub ? copy.automaticHubFootnote : copy.primaryFootnote)
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 8)
                .padding(.horizontal, 4)
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
    }

    /// One row while the awake primary computer is the one answering; two rows would repeat its name.
    @ViewBuilder
    private var machineRows: some View {
        if brain.availability == .primary, let answering = brain.answeringNow {
            machineRow("desktopcomputer", machines.name(of: answering), copy.primaryAnswering)
        } else {
            machineRow(
                "cpu",
                brain.answeringNow.map { machines.name(of: $0) } ?? copy.nobodyAnswers,
                brain.answeringNow != nil ? copy.answeringForBot : (brain.availability == .waiting ? copy.messagesWait : nil)
            )
            hairline
            machineRow(
                brain.failover == nil ? "desktopcomputer" : "moon",
                brain.primaryNow.map { machines.name(of: $0) } ?? copy.unknownPrimary,
                brain.failover == nil ? copy.primaryTitle : copy.primaryAsleep
            )
        }
    }

    private func machineRow(_ symbol: String, _ title: String, _ detail: String?) -> some View {
        HStack(spacing: 12) {
            Image(systemName: symbol)
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(palette.icon.color)
                .frame(width: 28, height: 28)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                if let detail {
                    Text(detail)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
    }

    private var selected: String? { phase.pick ?? brain.primarySet }

    private var selectedLabel: String {
        if let selected { return machines.name(of: selected) }
        return brain.primary.map { copy.autoWith(machines.name(of: $0)) } ?? copy.auto
    }

    private var isSwitching: Bool {
        if case .switching = phase { return true }
        return false
    }

    private var pickerRow: some View {
        Button { viewModel.togglePoolChoices() } label: {
            HStack(spacing: 8) {
                Text(copy.choosePrimary)
                    .font(.subheadline)
                    .foregroundStyle(palette.foreground.color)
                Spacer(minLength: 8)
                Text(selectedLabel)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                Image(systemName: phase == .choosing ? "chevron.down" : "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(isSwitching)
    }

    @ViewBuilder
    private var choices: some View {
        choiceRow(copy.autoChoice, isSelected: brain.primarySet == nil) { viewModel.pickPoolPrimary(nil) }
        ForEach(brain.choices(machines)) { machine in
            choiceRow(copy.choice(machine, isThisComputer: machine.id == brain.machine), isSelected: brain.primarySet == machine.id) {
                viewModel.pickPoolPrimary(machine.id)
            }
        }
    }

    private func choiceRow(_ label: String, isSelected: Bool, action: @escaping () -> Void) -> some View {
        VStack(spacing: 0) {
            hairline
            Button(action: action) {
                HStack(spacing: 8) {
                    Text(label)
                        .font(.subheadline)
                        .foregroundStyle(palette.foreground.color)
                        .multilineTextAlignment(.leading)
                    Spacer(minLength: 8)
                    if isSelected {
                        Image(systemName: "checkmark")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(palette.foreground.color)
                            .accessibilityHidden(true)
                    }
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(isSelected ? .isSelected : [])
        }
    }

    @ViewBuilder
    private var phaseStatus: some View {
        switch phase {
        case .idle, .choosing:
            EmptyView()
        case .confirming(let target):
            status(target.map { copy.confirmPrimary(machines.name(of: $0)) } ?? copy.confirmAuto) {
                GoatBotActionChip(label: copy.switchAction) { set(target, previous: brain.primarySet) }
                GoatBotActionChip(label: copy.cancel) { viewModel.cancelPoolChange() }
            }
        case .switching:
            status(copy.switching) { EmptyView() }
        case .done(let target, let previous, _):
            status(target.map { copy.nowPrimary(machines.name(of: $0)) } ?? copy.backOnAuto) {
                if previous != target {
                    GoatBotActionChip(label: previous.map { copy.switchBack(machines.name(of: $0)) } ?? copy.switchBackToAuto) {
                        set(previous, previous: target)
                    }
                }
            }
        case .failed(let target, let previous, let message):
            status(copy.switchFailed(message)) {
                GoatBotActionChip(label: copy.tryAgain) { set(target, previous: previous) }
                GoatBotActionChip(label: copy.cancel) { viewModel.cancelPoolChange() }
            }
        }
    }

    private func set(_ target: String?, previous: String?) {
        Task { await viewModel.setPoolPrimary(target, previous: previous) }
    }

    private func status<Actions: View>(_ text: String, @ViewBuilder actions: () -> Actions) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            hairline
            Text(text)
                .font(.subheadline)
                .foregroundStyle(palette.foreground.color)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 8)
                .accessibilityAddTraits(.updatesFrequently)
            GoatBotWrapLayout(spacing: 8) { actions() }
        }
        .padding(.bottom, 4)
    }

    private var hairline: some View {
        Rectangle()
            .fill(palette.hairlineColor)
            .frame(height: GoatTokens.Layout.hairlineWidth)
            .accessibilityHidden(true)
    }
}

/// The main bot chat's failover notice (RN pool/PoolFailoverBanner.tsx): the primary computer sleeps, and who answers.
struct GoatBotPoolFailoverBanner: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel

    var body: some View {
        if let notice = viewModel.visibleFailover {
            let copy = GoatBotParityCopy(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
            let machines = viewModel.parity.live.machines
            HStack(spacing: 12) {
                Image(systemName: "moon")
                    .font(.system(size: 16))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
                Text(copy.failover(
                    sleeping: machines.name(of: notice.sleepingMachine), answering: notice.answeredBy.map { machines.name(of: $0) }
                ))
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                Button(copy.dismiss) { viewModel.dismissFailover(notice.id) }
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .buttonStyle(.plain)
                    .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                    .accessibilityLabel(copy.dismissNotice)
            }
            .padding(.horizontal, GoatBotFullMetrics.feedGutter)
            .padding(.vertical, 4)
        }
    }
}
