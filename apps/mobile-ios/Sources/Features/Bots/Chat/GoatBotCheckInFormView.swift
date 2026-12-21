import SwiftUI

/// R16-10: "Check in on me" on GOAT Bot Home (RN MobileBotCheckInForm.tsx:35-195): time, Monday to Sunday chips, Cancel
/// and Save. The view model owns the draft, so it outlives the sheet closing.
struct GoatBotCheckInFormView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel
    /// RN pickingTime: the time wheel shows under the Time row after a tap.
    @State private var pickingTime = false

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private var draft: GoatBotCheckInDraft { viewModel.routineEdit.checkIn }

    var body: some View {
        if viewModel.showsCheckInButton {
            Button(action: viewModel.openCheckIn) {
                HStack(spacing: 10) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(GoatBotHomeL10n.checkInTitle(locale: effectiveLocale))
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                        Text(GoatBotHomeL10n.checkInSubtitle(locale: effectiveLocale))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 8)
                    Image(systemName: "chevron.right")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .accessibilityHidden(true)
                }
                .padding(.vertical, 6)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .overlay(alignment: .bottom) {
                if !viewModel.routines.isEmpty {
                    Rectangle()
                        .fill(palette.hairlineColor)
                        .frame(height: GoatTokens.Layout.hairlineWidth)
                        .accessibilityHidden(true)
                }
            }
        } else if viewModel.showsCheckInFields {
            fields
        }
    }

    private var fields: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(GoatBotHomeL10n.checkInHelp(botName: viewModel.bot?.name ?? "GOAT Bot", existing: viewModel.checkInExists, locale: effectiveLocale))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
            Button {
                pickingTime.toggle()
            } label: {
                HStack {
                    Text(GoatBotHomeL10n.checkInTimeLabel(locale: effectiveLocale))
                        .foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 12)
                    Text(draft.timeOfDay)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .monospacedDigit()
                }
                .font(.subheadline)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(GoatBotRoutineCrudCopy.timeAccessibilityLabel(draft.timeOfDay))
            .accessibilityAddTraits(.isButton)
            if pickingTime {
                timePicker
            }
            PairingFlowLayout(spacing: 8) {
                ForEach(GoatBotCheckIn.weekOrder, id: \.self) { day in
                    dayChip(day)
                }
            }
            if let error = draft.error {
                Text(error)
                    .font(.subheadline)
                    .foregroundStyle(palette.danger.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 16) {
                Spacer(minLength: 0)
                Button(action: viewModel.cancelCheckIn) {
                    Text(GoatBotHomeL10n.cancel(locale: effectiveLocale))
                        .font(.subheadline)
                        .foregroundStyle(palette.foreground.color)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                Button {
                    Task { await viewModel.saveCheckIn() }
                } label: {
                    Text(GoatBotHomeL10n.save(locale: effectiveLocale))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                .disabled(viewModel.checkInSaveDisabled)
                .opacity(viewModel.checkInSaveDisabled ? 0.45 : 1)
            }
        }
        .padding(.vertical, 8)
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)
                .accessibilityHidden(true)
        }
    }

    /// RN weekday chip: the selected day sits on the selected-row fill (MobileBotCheckInForm.tsx:146-162).
    private func dayChip(_ day: Int) -> some View {
        let selected = draft.weekdays.contains(day)
        return Button {
            viewModel.toggleCheckInDay(day)
        } label: {
            Text(GoatBotHomeL10n.weekdayLabel(day, locale: effectiveLocale))
                .font(.subheadline)
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 12)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background {
                    if selected {
                        RoundedRectangle(cornerRadius: 6, style: .continuous).fill(palette.rowSelected.color)
                    }
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    /// RN DateTimePicker mode "time", spinner on iOS.
    @ViewBuilder
    private var timePicker: some View {
        let binding = Binding<Date>(
            get: { GoatBotCheckInFormView.date(from: draft.timeOfDay) },
            set: { viewModel.setCheckInTime(GoatBotCheckInFormView.timeOfDay(from: $0)) }
        )
        #if os(iOS)
        DatePicker(GoatBotRoutineCrudCopy.time, selection: binding, displayedComponents: .hourAndMinute)
            .datePickerStyle(.wheel)
            .labelsHidden()
        #else
        DatePicker(GoatBotRoutineCrudCopy.time, selection: binding, displayedComponents: .hourAndMinute)
            .labelsHidden()
        #endif
    }

    /// RN timeValue: today at the draft's "HH:mm" (09:00 when it cannot be read).
    static func date(from timeOfDay: String, calendar: Calendar = .current, now: Date = Date()) -> Date {
        let parts = timeOfDay.split(separator: ":").compactMap { Int($0) }
        let hour = parts.first ?? 9
        let minute = parts.count > 1 ? parts[1] : 0
        return calendar.date(bySettingHour: hour, minute: minute, second: 0, of: now) ?? now
    }

    /// RN onValueChange: the picked time as zero-padded "HH:mm".
    static func timeOfDay(from date: Date, calendar: Calendar = .current) -> String {
        let parts = calendar.dateComponents([.hour, .minute], from: date)
        return String(format: "%02d:%02d", parts.hour ?? 0, parts.minute ?? 0)
    }
}
