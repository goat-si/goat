import SwiftUI

/// One routine (RN MobileBotRoutines row): summary, switch, run dots, prompt, and Run now.
struct GoatBotRoutineRowView: View {
    @Environment(\.goatPalette) private var palette
    let viewModel: GoatBotFullViewModel
    let routine: GoatBotRoutine

    private var expanded: Bool { viewModel.expandedRoutineIDs.contains(routine.id) }

    /// Up to six newest runs, drawn oldest to newest.
    private var shownRuns: [GoatBotRoutineRun] {
        Array(routine.recentRuns.prefix(GoatBotRoutineCopy.runsShown).reversed())
    }

    private var openRun: GoatBotRoutineRun? {
        guard let firingID = viewModel.openRunByRoutineID[routine.id] else { return nil }
        return shownRuns.first { $0.id == firingID }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .center, spacing: 12) {
                Button {
                    viewModel.toggleRoutineExpanded(routine.id)
                } label: {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(routine.title)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(palette.foreground.color)
                            .fixedSize(horizontal: false, vertical: true)
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            GoatBotMetaChip(label: routine.schedule.label)
                            Text(routine.nextRunText(now: viewModel.currentDate))
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        HStack(alignment: .center, spacing: 6) {
                            Image(systemName: routine.lastFailed ? "exclamationmark.circle" : "checkmark.circle")
                                .font(.system(size: 14))
                                .foregroundStyle(routine.lastFailed ? palette.danger.color : palette.iconMuted.color)
                                .accessibilityHidden(true)
                            Text(routine.lastRunText(now: viewModel.currentDate))
                                .font(.caption)
                                .foregroundStyle(routine.lastFailed ? palette.danger.color : palette.foregroundMuted.color)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityValue(expanded ? "Expanded" : "Collapsed")

                GoatBotRoutineSwitch(
                    isOn: routine.enabled,
                    disabled: viewModel.isSwitchDisabled(routine),
                    label: routine.switchAccessibilityLabel
                ) {
                    Task { await viewModel.setRoutineEnabled(routine.id, enabled: !routine.enabled) }
                }
            }

            if !shownRuns.isEmpty {
                runStrip
            }
            if let openRun {
                Text(panelText(openRun))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if expanded {
                Text(routine.prompt)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let note = routine.webhookNote {
                Text(note)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if routine.showsRunNow {
                GoatBotActionChip(
                    label: GoatBotRoutineCopy.runNow,
                    isDisabled: viewModel.runsInFlight.contains(routine.id)
                ) {
                    viewModel.requestRunNow(routine.id)
                }
            }
            if let error = viewModel.routineErrors[routine.id] {
                alert(error)
            }
            if let error = viewModel.runErrors[routine.id] {
                alert(error)
            }
        }
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var runStrip: some View {
        HStack(spacing: 0) {
            ForEach(shownRuns) { run in
                let selected = viewModel.openRunByRoutineID[routine.id] == run.id
                Button {
                    viewModel.toggleRunPanel(routineID: routine.id, firingID: run.id)
                } label: {
                    ZStack {
                        if selected {
                            Circle().fill(palette.rowSelected.color)
                        }
                        GoatBotRunMark(shape: run.shape)
                    }
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(run.accessibleName(clock: viewModel.clock))
                .accessibilityValue(selected ? "Expanded" : "Collapsed")
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(GoatBotRoutineCopy.recentRuns(routine.title))
    }

    private func panelText(_ run: GoatBotRoutineRun) -> String {
        goatBotRunPanelText(
            run,
            isNewest: run.id == routine.recentRuns.first?.id,
            lastRunError: routine.lastRun?.error,
            botName: viewModel.bot?.name ?? ""
        )
    }

    private func alert(_ text: String) -> some View {
        Text(text)
            .font(.subheadline)
            .foregroundStyle(palette.danger.color)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityAddTraits(.updatesFrequently)
    }
}

/// Drawn 51 by 31 capsule. The system switch is not used.
struct GoatBotRoutineSwitch: View {
    @Environment(\.goatPalette) private var palette
    let isOn: Bool
    let disabled: Bool
    let label: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            ZStack(alignment: isOn ? .trailing : .leading) {
                Capsule()
                    .fill(isOn ? palette.primary.color : palette.iconMuted.color.opacity(0.35))
                    .overlay {
                        if !isOn {
                            Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                        }
                    }
                    .frame(width: 51, height: 31)
                Circle()
                    .fill(isOn ? palette.card.color : palette.foregroundMuted.color)
                    .shadow(color: Color.black.opacity(0.12), radius: 1.5, x: 0, y: 1)
                    .frame(width: 27, height: 27)
                    .padding(.horizontal, 2)
            }
            .frame(width: 51, height: 31)
            .goatMinTouchTarget()
            .opacity(disabled ? 0.45 : 1)
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .accessibilityLabel(label)
        .accessibilityValue(isOn ? "On" : "Off")
        .accessibilityAddTraits(.isToggle)
        .accessibilityRemoveTraits(.isButton)
    }
}

/// Hairline capsule for a routine cadence. 14pt clock, 13pt muted label, grouped fill.
struct GoatBotMetaChip: View {
    @Environment(\.goatPalette) private var palette
    let label: String

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "clock")
                .font(.system(size: 14))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(label)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 2)
        .background(palette.groupedCard.color, in: Capsule())
        .overlay(
            Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .fixedSize(horizontal: true, vertical: false)
    }
}

/// 44pt hit target around a 36pt screen-filled capsule with a hairline rim and a 14pt medium label.
struct GoatBotActionChip: View {
    @Environment(\.goatPalette) private var palette
    let label: String
    var isDisabled = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(label)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .padding(.horizontal, 14)
                .frame(minHeight: 36)
                .background(palette.screen.color, in: Capsule())
                .overlay(
                    Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                )
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
        .opacity(isDisabled ? 0.45 : 1)
        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
    }
}

/// Outcome mark. The shape carries the state. Only a failed run uses danger.
private struct GoatBotRunMark: View {
    @Environment(\.goatPalette) private var palette
    let shape: GoatBotRunShape

    var body: some View {
        switch shape {
        case .filledCircle:
            Circle()
                .fill(palette.foreground.color)
                .frame(width: 12, height: 12)
        case .bar:
            RoundedRectangle(cornerRadius: 1, style: .continuous)
                .fill(palette.foregroundMuted.color)
                .frame(width: 12, height: 4)
        case .filledSquare:
            Rectangle()
                .fill(palette.danger.color)
                .frame(width: 12, height: 12)
        case .hollowDiamond:
            RoundedRectangle(cornerRadius: 1, style: .continuous)
                .strokeBorder(palette.foregroundMuted.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                .frame(width: 10, height: 10)
                .rotationEffect(.degrees(45))
        case .hollowSquare:
            Rectangle()
                .strokeBorder(palette.foregroundMuted.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                .frame(width: 12, height: 12)
        }
    }
}
