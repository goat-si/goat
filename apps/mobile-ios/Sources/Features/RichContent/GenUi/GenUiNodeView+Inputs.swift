import SwiftUI

/// RN GenUiNodeView.tsx:580-694 and :225-345: button, text_input, select, toggle, slider and radio_group.
extension GenUiNodeView {
    @ViewBuilder
    var inputView: some View {
        switch node {
        case .button(let id, let label, let intentId, let variant, let nodeDisabled):
            let isDisabled = disabled || nodeDisabled == true || !context.canTriggerIntent(intentId)
            GenUiButtonView(label: textOverride ?? label, variant: variant ?? .secondary, disabled: isDisabled, palette: palette) {
                context.onTriggerIntent(intentId)
            }
            .accessibilityIdentifier("genui-node-button-\(id)")
        case .textInput(let id, let label, let stateKey, let placeholder, let multiline, let submitIntentId):
            let key = context.evaluated.valueKeyByNodeId[id] ?? stateKey
            GenUiTextInputView(label: label, placeholder: placeholder ?? "", multiline: multiline == true,
                               text: Self.inputText(context.evaluated.values[key]), disabled: disabled, palette: palette,
                               onChange: { context.onStateChange(key, .string($0)) },
                               onSubmit: {
                                   guard multiline != true, let submitIntentId, !disabled,
                                         context.canTriggerIntent(submitIntentId) else { return }
                                   context.onTriggerIntent(submitIntentId)
                               })
        case .select(let id, let label, let stateKey, let options):
            let key = context.evaluated.valueKeyByNodeId[id] ?? stateKey
            // RN writes the node's own stateKey on pick and reads the bound one (GenUiNodeView.tsx:259,626).
            GenUiSelectView(label: label, options: options, value: context.evaluated.values[key], disabled: disabled,
                            palette: palette) { context.onStateChange(stateKey, .string($0)) }
        case .toggle(let id, let label, let stateKey, let description):
            let key = context.evaluated.valueKeyByNodeId[id] ?? stateKey
            let checked = context.evaluated.values[key] == .bool(true)
            GenUiToggleView(label: label, description: description, checked: checked, disabled: disabled, palette: palette) {
                context.onStateChange(key, .bool(!checked))
            }
        case .slider(let id, let label, let stateKey, let min, let max, let step, let unit):
            let key = context.evaluated.valueKeyByNodeId[id] ?? stateKey
            let value: Double = {
                if case .number(let number)? = context.evaluated.values[key], number.isFinite { return number }
                return min
            }()
            GenUiSliderView(label: label, unit: unit ?? "", value: value,
                            math: GenUiSliderMath(min: min, max: max, step: step ?? 1),
                            disabled: disabled, palette: palette) { context.onStateChange(key, .number($0)) }
        case .radioGroup(let id, let label, let stateKey, let options):
            let key = context.evaluated.valueKeyByNodeId[id] ?? stateKey
            let selected: String = {
                if case .string(let value)? = context.evaluated.values[key] { return value }
                return options.first?.value ?? ""
            }()
            GenUiRadioGroupView(label: label, options: options, selected: selected, disabled: disabled, palette: palette) {
                context.onStateChange(key, .string($0))
            }
        default:
            EmptyView()
        }
    }

    /// RN text_input: a string as it is, a number as JavaScript prints it, anything else empty.
    static func inputText(_ value: GenUiStateValue?) -> String {
        switch value {
        case .string(let text)?: text
        case .number(let number)?: GenUiRuntime.numberText(number)
        default: ""
        }
    }
}

/// Slider arithmetic that stays finite for any min < max the contract accepts (a card may say -1e308 and 1e308, whose
/// span overflows to infinity): every result a view uses is finite, fractions are in 0...1 and committed values are in
/// min...max.
struct GenUiSliderMath: Equatable {
    let min: Double
    let max: Double
    let step: Double

    /// Where value sits between min and max, 0...1; 0 when it cannot be computed.
    func fraction(of value: Double) -> Double {
        guard value.isFinite, min.isFinite, max.isFinite, min < max else { return 0 }
        // Halving both sides keeps the subtraction finite.
        let result = (value / 2 - min / 2) / (max / 2 - min / 2)
        guard result.isFinite else { return 0 }
        return Swift.max(0, Swift.min(1, result))
    }

    /// The value at a fraction of the track.
    func value(atFraction fraction: Double) -> Double {
        let clamped = fraction.isFinite ? Swift.max(0, Swift.min(1, fraction)) : 0
        let result = min * (1 - clamped) + max * clamped
        return result.isFinite ? Swift.max(min, Swift.min(max, result)) : min
    }

    /// RN commit: snapped to the step from min and clamped to min...max; nil when nothing finite results.
    func committed(_ raw: Double) -> Double? {
        guard raw.isFinite, min.isFinite, max.isFinite, min < max else { return nil }
        var result = raw
        if step.isFinite, step > 0 {
            let steps = ((raw / 2 - min / 2) / step * 2).rounded()
            let stepped = min + steps * step
            if stepped.isFinite { result = stepped }
        }
        return Swift.max(min, Swift.min(max, result))
    }
}

struct GenUiButtonView: View {
    let label: String
    let variant: GenUiButtonVariant
    let disabled: Bool
    let palette: GoatColorPalette
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(label)
                .font(.system(size: 14, weight: !disabled && (variant == .primary || variant == .danger) ? .semibold : .medium))
                .foregroundStyle(foreground)
                .padding(.horizontal, 16)
                .frame(minWidth: 48, minHeight: 48)
                .background(background, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(border, lineWidth: 1))
                .opacity(disabled ? 0.6 : 1)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(disabled)
    }

    // RN buttonClasses / buttonLabelClasses (GenUiNodeView.tsx:57-84).
    private var background: Color {
        if disabled { return GenUiStyle.subtleStrong(palette) }
        switch variant {
        case .primary: return palette.primary.color
        case .danger: return palette.card.color
        case .ghost: return .clear
        case .secondary: return GenUiStyle.subtle(palette)
        }
    }

    private var border: Color {
        if disabled { return palette.border.color }
        switch variant {
        case .primary: return palette.primary.color
        case .danger: return GenUiStyle.dangerBorder(palette)
        case .ghost: return .clear
        case .secondary: return palette.border.color
        }
    }

    private var foreground: Color {
        if disabled { return palette.foregroundMuted.color }
        switch variant {
        case .primary: return palette.primaryForeground.color
        case .danger: return palette.danger.color
        case .ghost, .secondary: return palette.foreground.color
        }
    }
}

struct GenUiTextInputView: View {
    let label: String
    let placeholder: String
    let multiline: Bool
    let text: String
    let disabled: Bool
    let palette: GoatColorPalette
    let onChange: (String) -> Void
    let onSubmit: () -> Void
    @Environment(\.threadFeedStaticRendering) private var staticRendering

    /// Headless renders cannot draw a platform text field; they draw its text or placeholder.
    @ViewBuilder
    private var field: some View {
        if staticRendering {
            Text(text.isEmpty ? placeholder : text)
                .foregroundStyle(text.isEmpty ? palette.foregroundMuted.color : palette.foreground.color)
                .frame(maxWidth: .infinity, alignment: .leading)
        } else {
            TextField(placeholder, text: Binding(get: { draft ?? text }, set: { draft = $0 }), axis: multiline ? .vertical : .horizontal)
        }
    }

    /// The field edits a local copy, sent to the card on each change and replaced when the card's value changes (reset).
    @State private var draft: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(label).font(.system(size: 12, weight: .medium)).foregroundStyle(palette.foregroundMuted.color)
            field
                .lineLimit(multiline ? 3...8 : 1...1)
                .font(.system(size: 14))
                .foregroundStyle(palette.foreground.color)
                .textFieldStyle(.plain)
                .disabled(disabled)
                .onSubmit(onSubmit)
                .onChange(of: draft) { _, value in
                    if let value, value != text { onChange(value) }
                }
                .onChange(of: text) { _, value in
                    if value != draft { draft = value }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .frame(minHeight: multiline ? 96 : 48, alignment: multiline ? .topLeading : .leading)
                .background(GenUiStyle.subtle(palette), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.border.color, lineWidth: 1))
                .accessibilityLabel(Text(label))
        }
    }
}

struct GenUiSelectView: View {
    let label: String
    let options: [GenUiSelectOption]
    let value: GenUiStateValue?
    let disabled: Bool
    let palette: GoatColorPalette
    let onPick: (String) -> Void
    @State private var open = false

    /// RN SelectNodeView: the bound value when it is one of the options, else the first option.
    static func selected(_ value: GenUiStateValue?, options: [GenUiSelectOption]) -> String {
        if case .string(let text)? = value, options.contains(where: { $0.value == text }) { return text }
        return options.first?.value ?? ""
    }

    var body: some View {
        let selected = Self.selected(value, options: options)
        VStack(alignment: .leading, spacing: 4) {
            Text(label).font(.system(size: 12, weight: .medium)).foregroundStyle(palette.foregroundMuted.color)
            Button { open.toggle() } label: {
                HStack {
                    Text(options.first(where: { $0.value == selected })?.label ?? "").font(.system(size: 14))
                        .foregroundStyle(palette.foreground.color)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Text(open ? "-" : "+").font(.system(size: 12)).foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(.horizontal, 12)
                .frame(minHeight: 48)
                .background(GenUiStyle.subtle(palette), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.border.color, lineWidth: 1))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(disabled)
            .accessibilityLabel(Text(label))
            .accessibilityValue(Text(options.first(where: { $0.value == selected })?.label ?? ""))
            if open {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(options.enumerated()), id: \.offset) { _, option in
                        Button {
                            onPick(option.value)
                            open = false
                        } label: {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(option.label).font(.system(size: 14)).foregroundStyle(palette.foreground.color)
                                if let description = option.description {
                                    Text(description).font(.system(size: 12)).foregroundStyle(palette.foregroundMuted.color)
                                }
                            }
                            .padding(.horizontal, 12)
                            .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
                            .background(option.value == selected ? GenUiStyle.subtle(palette) : palette.card.color)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(disabled)
                        .accessibilityAddTraits(option.value == selected ? [.isSelected] : [])
                    }
                }
                .background(palette.card.color)
                .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.border.color, lineWidth: 1))
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            }
        }
    }
}

struct GenUiToggleView: View {
    let label: String
    let description: String?
    let checked: Bool
    let disabled: Bool
    let palette: GoatColorPalette
    let onToggle: () -> Void

    var body: some View {
        Button(action: onToggle) {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(label).font(.system(size: 14, weight: .medium)).foregroundStyle(palette.foreground.color)
                    if let description {
                        Text(description).font(.system(size: 12)).foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                // RN's 56 x 32 pill (GenUiNodeView.tsx:652-654).
                Capsule()
                    .fill(checked ? palette.primary.color : GenUiStyle.subtleStrong(palette))
                    .overlay(Capsule().strokeBorder(checked ? palette.primary.color : palette.border.color, lineWidth: 1))
                    .overlay(alignment: checked ? .trailing : .leading) {
                        Circle().fill(checked ? palette.primaryForeground.color : palette.foregroundMuted.color)
                            .frame(width: 20, height: 20)
                            .padding(5)
                    }
                    .frame(width: 56, height: 32)
            }
            .frame(minHeight: 48)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(label))
        .accessibilityValue(Text(checked ? "1" : "0"))
        .accessibilityAddTraits(.isToggle)
    }
}

struct GenUiSliderView: View {
    let label: String
    let unit: String
    let value: Double
    let math: GenUiSliderMath
    let disabled: Bool
    let palette: GoatColorPalette
    let onCommit: (Double) -> Void

    var body: some View {
        let text = GenUiRuntime.numberText(value) + unit
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                Text(label).font(.system(size: 12, weight: .medium)).foregroundStyle(palette.foregroundMuted.color)
                Spacer(minLength: 0)
                Text(text).font(.system(size: 12, weight: .semibold)).monospacedDigit().foregroundStyle(palette.foreground.color)
            }
            HStack(spacing: 8) {
                stepButton("-", accessibility: "\(label) -") { commit(value - math.step) }
                GeometryReader { proxy in
                    GenUiBarView(fraction: math.fraction(of: value), palette: palette)
                        .frame(maxHeight: .infinity)
                        .contentShape(Rectangle())
                        .onTapGesture { location in
                            guard !disabled, proxy.size.width > 0 else { return }
                            commit(math.value(atFraction: location.x / proxy.size.width))
                        }
                }
                .frame(minWidth: 48, minHeight: 48, maxHeight: 48)
                .accessibilityElement()
                .accessibilityLabel(Text(label))
                .accessibilityValue(Text(text))
                .accessibilityAdjustableAction { direction in
                    switch direction {
                    case .increment: commit(value + math.step)
                    case .decrement: commit(value - math.step)
                    @unknown default: break
                    }
                }
                stepButton("+", accessibility: "\(label) +") { commit(value + math.step) }
            }
        }
    }

    private func commit(_ raw: Double) {
        guard !disabled, let next = math.committed(raw), next != value else { return }
        onCommit(next)
    }

    private func stepButton(_ title: String, accessibility: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title).font(.system(size: 16)).foregroundStyle(palette.foreground.color)
                .frame(width: 48, height: 48)
                .background(GenUiStyle.subtle(palette), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .accessibilityLabel(Text(accessibility))
    }
}

struct GenUiRadioGroupView: View {
    let label: String
    let options: [GenUiSelectOption]
    let selected: String
    let disabled: Bool
    let palette: GoatColorPalette
    let onPick: (String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(label).font(.system(size: 12, weight: .medium)).foregroundStyle(palette.foregroundMuted.color)
            ForEach(Array(options.enumerated()), id: \.offset) { _, option in
                let checked = option.value == selected
                Button { onPick(option.value) } label: {
                    HStack(spacing: 12) {
                        Circle().strokeBorder(checked ? palette.primary.color : palette.border.color, lineWidth: 1)
                            .overlay { if checked { Circle().fill(palette.primary.color).frame(width: 12, height: 12) } }
                            .frame(width: 20, height: 20)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(option.label).font(.system(size: 14, weight: .medium)).foregroundStyle(palette.foreground.color)
                            if let description = option.description {
                                Text(description).font(.system(size: 12)).foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .padding(.horizontal, 8)
                    .frame(minHeight: 48)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(disabled)
                .accessibilityAddTraits(checked ? [.isSelected] : [])
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(Text(label))
    }
}
