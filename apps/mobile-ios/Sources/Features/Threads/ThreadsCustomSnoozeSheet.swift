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

    public var body: some View {
        NavigationStack {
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
                .padding(GoatTokens.Layout.screenHorizontalPadding)
                .foregroundStyle(palette.foreground.color)
            }
            .scrollIndicators(.hidden)
            .background(palette.sheet.color)
            .navigationTitle(ThreadsCustomSnoozeCopy.title)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            .toolbarBackground(palette.sheet.color, for: .navigationBar)
            .toolbarBackground(.visible, for: .navigationBar)
            #endif
            .toolbar { snoozeToolbar }
            .onChange(of: mode) { _, _ in errorMessage = nil }
            .onChange(of: wakeDate) { _, _ in errorMessage = nil }
            .onChange(of: amount) { _, _ in errorMessage = nil }
            .onChange(of: unit) { _, _ in errorMessage = nil }
        }
        .background(palette.sheet.color)
        .presentationDetents([.height(sheetHeight)])
        .presentationBackground(palette.sheet.color)
        #if os(iOS)
        .presentationDragIndicator(.hidden)
        .presentationContentInteraction(.scrolls)
        #endif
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

    @ToolbarContentBuilder
    private var snoozeToolbar: some ToolbarContent {
        ToolbarItem(placement: .cancellationAction) {
            Button(action: onClose) {
                Image(systemName: "xmark")
                    .font(.body.weight(.semibold))
            }
            .accessibilityLabel(ThreadsCustomSnoozeCopy.cancelAccessibilityLabel)
            .tint(palette.foreground.color)
        }
        ToolbarItem(placement: .confirmationAction) {
            Button(action: { submit() }) {
                Image(systemName: "checkmark")
                    .font(.body.weight(.semibold))
            }
            .buttonStyle(.borderedProminent)
            .tint(palette.primary.color)
            .accessibilityLabel(ThreadsCustomSnoozeCopy.confirmAccessibilityLabel)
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
