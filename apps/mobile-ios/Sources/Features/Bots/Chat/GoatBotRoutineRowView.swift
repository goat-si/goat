import SwiftUI

/// One routine (RN MobileBotRoutines row): summary, switch, run dots, prompt, and Run now.
struct GoatBotRoutineRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel
    let routine: GoatBotRoutine

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private var expanded: Bool { viewModel.expandedRoutineIDs.contains(routine.id) }

    private var lastRunIconName: String {
        switch routine.lastRunSeverity {
        case .success: return "checkmark.circle"
        case .warning: return "exclamationmark.triangle.fill"
        case .error: return "exclamationmark.circle.fill"
        case .neutral: return "clock"
        }
    }

    private var lastRunColor: Color {
        switch routine.lastRunSeverity {
        case .success, .neutral: return palette.foregroundMuted.color
        case .warning: return palette.warning.color
        case .error: return palette.danger.color
        }
    }

    private var lastRunIconColor: Color {
        switch routine.lastRunSeverity {
        case .success, .neutral: return palette.iconMuted.color
        case .warning: return palette.warning.color
        case .error: return palette.danger.color
        }
    }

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
                            GoatBotMetaChip(label: routine.schedule.localizedLabel(locale: effectiveLocale))
                            Text(routine.localizedNextRunText(now: viewModel.currentDate, locale: effectiveLocale))
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        HStack(alignment: .top, spacing: 6) {
                            Image(systemName: lastRunIconName)
                                .font(.system(size: 13))
                                .foregroundStyle(lastRunIconColor)
                                .padding(.top, 1)
                                .accessibilityHidden(true)
                            Text(routine.localizedLastRunText(now: viewModel.currentDate, locale: effectiveLocale))
                                .font(.caption)
                                .foregroundStyle(lastRunColor)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityValue(expanded ? BotL10n.expanded(effectiveLocale) : BotL10n.collapsed(effectiveLocale))

                GoatBotRoutineSwitch(
                    isOn: routine.enabled,
                    disabled: viewModel.isSwitchDisabled(routine),
                    label: routine.switchAccessibilityLabel
                ) {
                    Task { await viewModel.setRoutineEnabled(routine.id, enabled: !routine.enabled) }
                }
            }

            if routine.showsRunStrip {
                VStack(alignment: .leading, spacing: 4) {
                    Text(GoatBotHomeL10n.recentRunsLabel(locale: effectiveLocale))
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.top, 2)
                    if routine.recentRunsIncomplete {
                        Text(GoatBotHomeL10n.couldNotReadRuns(locale: effectiveLocale))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    if !shownRuns.isEmpty {
                        runStrip
                    }
                }
            }
            if let openRun {
                VStack(alignment: .leading, spacing: 4) {
                    Text(goatBotRunPanelHeader(openRun, clock: viewModel.clock))
                        .font(.subheadline)
                        .foregroundStyle(palette.foreground.color)
                        .fixedSize(horizontal: false, vertical: true)
                    // A changed reply starts collapsed and is measured again (MobileRoutineRunStrip.tsx:124-125).
                    GoatBotRunReplyView(text: panelText(openRun))
                        .id(panelText(openRun))
                }
                .padding(.bottom, 4)
            }
            if expanded {
                Text(routine.prompt)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let note = viewModel.webhookNote(for: routine) {
                Text(note)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if routine.showsRunNow || viewModel.showsRoutineCrudControls {
                unifiedActionRow
            }
            if let error = viewModel.routineErrors[routine.id] {
                alert(error)
            }
            if let error = viewModel.runErrors[routine.id] {
                alert(error)
            }
            if let error = viewModel.routineEdit.deleteErrors[routine.id] {
                alert(error)
            }
        }
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// Single tidy action row: primary Run now + secondary Edit on the leading side,
    /// subdued destructive Delete on the trailing side (never 2 stacked lines of equal-weight pills).
    private var unifiedActionRow: some View {
        HStack(spacing: 8) {
            if routine.showsRunNow {
                GoatBotActionChip(
                    label: GoatBotHomeL10n.runNow(locale: effectiveLocale),
                    isDisabled: viewModel.runsInFlight.contains(routine.id)
                ) {
                    viewModel.requestRunNow(routine.id)
                }
            }
            if viewModel.showsRoutineCrudControls && viewModel.showsRoutineEdit {
                GoatBotActionChip(
                    label: GoatBotHomeL10n.edit(locale: effectiveLocale),
                    isDisabled: viewModel.isRoutineCrudDisabled(routine)
                ) {
                    viewModel.editRoutine(routine.id)
                }
            }
            Spacer(minLength: 0)
            if viewModel.showsRoutineCrudControls {
                Button {
                    viewModel.requestDeleteRoutine(routine.id)
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "trash")
                            .font(.system(size: 12, weight: .medium))
                            .accessibilityHidden(true)
                        Text(GoatBotHomeL10n.delete(locale: effectiveLocale))
                            .font(.system(size: 13, weight: .medium))
                            .lineLimit(1)
                    }
                    .foregroundStyle(palette.danger.color)
                    .padding(.horizontal, 10)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(viewModel.isRoutineCrudDisabled(routine))
                .opacity(viewModel.isRoutineCrudDisabled(routine) ? 0.45 : 0.85)
            }
        }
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
                .accessibilityValue(selected ? BotL10n.expanded(effectiveLocale) : BotL10n.collapsed(effectiveLocale))
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(GoatBotRoutineCopy.recentRuns(routine.title))
    }

    private func panelText(_ run: GoatBotRoutineRun) -> String {
        goatBotRunPanelText(
            run,
            isNewest: run.id == routine.recentRuns.first?.id,
            lastRun: routine.lastRun,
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
    @Environment(\.locale) private var locale
    let isOn: Bool
    let disabled: Bool
    let label: String
    let action: () -> Void

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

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
        .accessibilityValue(isOn ? BotL10n.chatSwitchOn(effectiveLocale) : BotL10n.chatSwitchOff(effectiveLocale))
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

/// RN MobileRunReply (MobileRoutineRunStrip.tsx:132-170): the reply clamped to six lines, and Show more / Show less
/// only when an unclamped copy, measured out of sight, needs more lines.
private struct GoatBotRunReplyView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let text: String
    @State private var expanded = false
    @State private var clampedHeight: CGFloat = 0
    @State private var fullHeight: CGFloat = 0

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var isLong: Bool { fullHeight > clampedHeight + 1 }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            reply(lineLimit: expanded ? nil : GoatBotRoutineCopy.replyLines)
                .background(GeometryReader { proxy in
                    Color.clear.onAppear { if !expanded { clampedHeight = proxy.size.height } }
                })
                .background(alignment: .topLeading) {
                    if !expanded {
                        reply(lineLimit: nil)
                            .background(GeometryReader { proxy in
                                Color.clear.onAppear { fullHeight = proxy.size.height }
                            })
                            .hidden()
                            .accessibilityHidden(true)
                    }
                }
            if isLong {
                Button {
                    expanded.toggle()
                } label: {
                    Text(expanded ? GoatBotHomeL10n.showLess(locale: effectiveLocale) : GoatBotHomeL10n.showMore(locale: effectiveLocale))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                }
                .buttonStyle(.plain)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .accessibilityLabel(expanded ? GoatBotHomeL10n.showLess(locale: effectiveLocale) : GoatBotHomeL10n.showMore(locale: effectiveLocale))
                .accessibilityValue(expanded ? BotL10n.expanded(effectiveLocale) : BotL10n.collapsed(effectiveLocale))
            }
        }
    }

    private func reply(lineLimit: Int?) -> some View {
        Text(text)
            .font(.subheadline)
            .foregroundStyle(palette.foregroundMuted.color)
            .lineLimit(lineLimit)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}
