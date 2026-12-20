import SwiftUI

/// RN iOS custom snooze sheet. Navigation stack inside a sheet, titled Custom snooze.
public struct ThreadsCustomSnoozeSheet: View {
    @Environment(\.goatPalette) private var palette
    private let onClose: () -> Void
    private let onSnooze: (Date) -> Void

    @State private var mode: ThreadsCustomSnoozeMode
    @State private var wakeDate: Date
    @State private var amount: Int
    @State private var unit: ThreadsSnoozeDurationUnit
    @State private var errorMessage: String?

    public init(onClose: @escaping () -> Void, onSnooze: @escaping (Date) -> Void) {
        self.onClose = onClose
        self.onSnooze = onSnooze
        _mode = State(initialValue: ThreadsCustomSnoozeCopy.defaultMode)
        _wakeDate = State(initialValue: Date(timeIntervalSinceNow: ThreadsCustomSnoozeCopy.defaultLeadTime))
        _amount = State(initialValue: ThreadsCustomSnoozeCopy.defaultDurationAmount)
        _unit = State(initialValue: ThreadsCustomSnoozeCopy.defaultDurationUnit)
    }

    private var popoverSurface: Color {
        RNWorkspaceSurfaces.cardAlt(for: palette)
    }

    public var body: some View {
        VStack(spacing: 0) {
            snoozeHeader
            ScrollView {
                VStack(alignment: .leading, spacing: GoatTokens.Layout.screenHorizontalPadding) {
                    modePicker
                    if mode == .date {
                        datePicker
                    } else {
                        durationPickers
                    }
                    if let errorMessage {
                        Text(errorMessage)
                            .font(.footnote)
                            .foregroundStyle(palette.danger.color)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .accessibilityLabel(errorMessage)
                    }
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.bottom, GoatTokens.Layout.screenHorizontalPadding)
                .foregroundStyle(palette.foreground.color)
            }
            .scrollIndicators(.hidden)
        }
        .background(popoverSurface.ignoresSafeArea())
        .onChange(of: mode) { _, _ in errorMessage = nil }
        .onChange(of: wakeDate) { _, _ in errorMessage = nil }
        .onChange(of: amount) { _, _ in errorMessage = nil }
        .onChange(of: unit) { _, _ in errorMessage = nil }
        .presentationDetents([.height(sheetHeight)])
        .presentationBackground(popoverSurface)
        #if os(iOS)
        .presentationDragIndicator(.hidden)
        .presentationContentInteraction(.scrolls)
        #endif
    }

    /// RN `SheetHeader` inside CustomSnoozeSheet.ios.tsx: circular bordered X on left, bold centered
    /// "Custom snooze", and solid primary circular checkmark on right (safe contrast in Light & Dark).
    private var snoozeHeader: some View {
        ZStack {
            Text(ThreadsCustomSnoozeCopy.title)
                .font(.system(size: 17, weight: .bold))
                .foregroundStyle(palette.foreground.color)
                .accessibilityAddTraits(.isHeader)

            HStack {
                Button(action: onClose) {
                    Image(systemName: "xmark")
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(palette.foreground.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .background(popoverSurface, in: Circle())
                        .overlay(
                            Circle()
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                        .contentShape(Circle())
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .accessibilityLabel(ThreadsCustomSnoozeCopy.cancelAccessibilityLabel)

                Spacer()

                Button(action: { submit() }) {
                    Image(systemName: "checkmark")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.primaryForeground.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .background(palette.primary.color, in: Circle())
                        .contentShape(Circle())
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .accessibilityLabel(ThreadsCustomSnoozeCopy.confirmAccessibilityLabel)
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.top, 14)
        .padding(.bottom, 12)
    }

    /// RN iOS popover height is 324, or 364 while the validation line is visible. Wheels are 180.
    private var sheetHeight: CGFloat {
        errorMessage == nil ? ThreadsCustomSnoozeMetrics.restingHeight : ThreadsCustomSnoozeMetrics.errorHeight
    }

    private var modePicker: some View {
        Picker(ThreadsCustomSnoozeCopy.modeAccessibilityLabel, selection: $mode) {
            Text(ThreadsCustomSnoozeCopy.dateModeLabel).tag(ThreadsCustomSnoozeMode.date)
            Text(ThreadsCustomSnoozeCopy.durationModeLabel).tag(ThreadsCustomSnoozeMode.duration)
        }
        .pickerStyle(.segmented)
        .accessibilityLabel(ThreadsCustomSnoozeCopy.modeAccessibilityLabel)
    }

    private var datePicker: some View {
        DatePicker(
            ThreadsCustomSnoozeCopy.untilAccessibilityLabel,
            selection: $wakeDate,
            displayedComponents: [.date, .hourAndMinute]
        )
        .snoozeWheelDatePicker()
        .frame(
            maxWidth: .infinity,
            minHeight: ThreadsCustomSnoozeMetrics.wheelHeight,
            maxHeight: ThreadsCustomSnoozeMetrics.wheelHeight
        )
        .accessibilityLabel(ThreadsCustomSnoozeCopy.untilAccessibilityLabel)
    }

    private var durationPickers: some View {
        HStack(spacing: 0) {
            Picker(ThreadsCustomSnoozeCopy.amountAccessibilityLabel, selection: $amount) {
                ForEach(
                    ThreadsCustomSnoozeCopy.minimumDurationAmount...ThreadsCustomSnoozeCopy.maximumDurationAmount,
                    id: \.self
                ) { value in
                    Text(String(value)).tag(value)
                }
            }
            .snoozeWheelPicker()
            .frame(
                maxWidth: .infinity,
                minHeight: ThreadsCustomSnoozeMetrics.wheelHeight,
                maxHeight: ThreadsCustomSnoozeMetrics.wheelHeight
            )
            .clipped()
            .accessibilityLabel(ThreadsCustomSnoozeCopy.amountAccessibilityLabel)

            Picker(ThreadsCustomSnoozeCopy.unitAccessibilityLabel, selection: $unit) {
                ForEach(ThreadsSnoozeDurationUnit.allCases, id: \.self) { option in
                    Text(option.label).tag(option)
                }
            }
            .snoozeWheelPicker()
            .frame(
                maxWidth: .infinity,
                minHeight: ThreadsCustomSnoozeMetrics.wheelHeight,
                maxHeight: ThreadsCustomSnoozeMetrics.wheelHeight
            )
            .clipped()
            .accessibilityLabel(ThreadsCustomSnoozeCopy.unitAccessibilityLabel)
        }
    }

    private func submit() {
        let calendar = threadsSnoozeCalendar(timeZone: .current, locale: .current)
        let input: ThreadsCustomSnoozeInput
        switch mode {
        case .date:
            input = .date(
                date: localSnoozeDate(wakeDate, calendar: calendar),
                time: localSnoozeTime(wakeDate, calendar: calendar)
            )
        case .duration:
            input = .duration(amount: String(amount), unit: unit)
        }
        let decision = decideCustomSnooze(input, now: Date(), calendar: calendar)
        guard let wake = decision.wake else {
            errorMessage = decision.errorMessage
            return
        }
        onSnooze(wake)
        onClose()
    }
}

private enum ThreadsCustomSnoozeMetrics {
    static let restingHeight: CGFloat = 324
    static let errorHeight: CGFloat = 364
    static let wheelHeight: CGFloat = 180
}

private extension View {
    @ViewBuilder
    func snoozeWheelPicker() -> some View {
        #if os(iOS)
        self.pickerStyle(.wheel).labelsHidden()
        #else
        self.labelsHidden()
        #endif
    }

    @ViewBuilder
    func snoozeWheelDatePicker() -> some View {
        #if os(iOS)
        self.datePickerStyle(.wheel).labelsHidden()
        #else
        self.labelsHidden()
        #endif
    }
}
