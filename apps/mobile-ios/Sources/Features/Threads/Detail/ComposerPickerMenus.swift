import SwiftUI

/// Speed choices from the model descriptors. Flat rows mark the current choice with a check (`PHIL-05`).
/// RN `ThreadSettingsControls.tsx:170-187`.
struct ComposerSpeedMenu<Label: View>: View {
    @Binding var state: ComposerPickerState
    @ViewBuilder let label: () -> Label

    var body: some View {
        Menu {
            if let speed = state.speedMenu {
                ForEach(speed.choices) { choice in
                    Toggle(
                        isOn: Binding(
                            get: { state.speedMenu?.currentID == choice.id },
                            set: { isOn in if isOn { state.setSpeed(choiceID: choice.id) } }
                        )
                    ) {
                        Text(ComposerPickerL10n.hostLabel(choice.label))
                        if let description = choice.description {
                            Text(description)
                        }
                    }
                }
            }
        } label: {
            label()
        }
        .menuOrder(.fixed)
    }
}

/// Runtime rows with descriptions. RN `thread-settings-options.ts:7-28` and `ThreadSettingsControls.tsx:257-275`.
struct ComposerRuntimeMenu<Label: View>: View {
    @Binding var state: ComposerPickerState
    @ViewBuilder let label: () -> Label

    var body: some View {
        Menu {
            ComposerRuntimeMenuRows(state: $state)
        } label: {
            label()
        }
        .menuOrder(.fixed)
    }
}

struct ComposerRuntimeMenuRows: View {
    @Binding var state: ComposerPickerState

    var body: some View {
        ForEach(state.runtimeChoices) { choice in
            Toggle(
                isOn: Binding(
                    get: { state.displayedRuntime == choice.mode },
                    set: { isOn in if isOn { state.setRuntime(choice.mode) } }
                )
            ) {
                Text(choice.label)
                Text(choice.description)
            }
        }
    }
}

/// Remaining descriptors, and optionally the Runtime submenu.
/// RN `ThreadSettingsControls.tsx:313-327` (corner) and `417-475` (footer).
struct ComposerOptionsMenu<Label: View>: View {
    @Binding var state: ComposerPickerState
    var includesRuntime: Bool = false
    @ViewBuilder let label: () -> Label

    var body: some View {
        Menu {
            ComposerOptionMenuRows(state: $state)
            if state.showsInteractionMode {
                Menu {
                    ForEach(ComposerInteractionMode.allCases) { mode in
                        Toggle(
                            isOn: Binding(
                                get: { state.config.interactionMode == mode },
                                set: { isOn in if isOn { state.setInteractionMode(mode) } }
                            )
                        ) {
                            Text(mode.label)
                        }
                    }
                } label: {
                    Text(ComposerPickerL10n.mode())
                    Text(state.config.interactionMode.label)
                }
            }
            if includesRuntime {
                if state.isRuntimeEditable {
                    Menu {
                        ComposerRuntimeMenuRows(state: $state)
                    } label: {
                        Text(ComposerPickerL10n.runtime())
                        Text(state.runtimeLabel)
                    }
                } else if state.showsReadOnlyRuntime {
                    Button {} label: {
                        Text(ComposerPickerL10n.runtime())
                        Text(state.runtimeLabel)
                    }
                    .disabled(true)
                }
            }
        } label: {
            label()
        }
        .menuOrder(.fixed)
    }
}

struct ComposerOptionMenuRows: View {
    @Binding var state: ComposerPickerState

    var body: some View {
        ForEach(state.extraDescriptors) { descriptor in
            ComposerOptionMenuRow(state: $state, descriptor: descriptor)
        }
    }
}

struct ComposerOptionMenuRow: View {
    @Binding var state: ComposerPickerState
    let descriptor: ProviderOptionDescriptor

    var body: some View {
        switch descriptor.kind {
        case .boolean:
            Toggle(
                ComposerPickerL10n.hostLabel(descriptor.label),
                isOn: Binding(
                    get: {
                        ComposerProviderOptions.boolValue(of: descriptor, selections: state.config.optionSelections)
                    },
                    set: { state.setOption(id: descriptor.id, value: .bool($0)) }
                )
            )
        case .select:
            let choices = ComposerProviderOptions.selectableChoices(descriptor)
            let current = ComposerProviderOptions.stringValue(of: descriptor, selections: state.config.optionSelections)
            Menu {
                ForEach(choices) { choice in
                    Toggle(
                        isOn: Binding(
                            get: { current == choice.id },
                            set: { isOn in
                                if isOn { state.setOption(id: descriptor.id, value: .string(choice.id)) }
                            }
                        )
                    ) {
                        Text(ComposerPickerL10n.hostLabel(choice.label))
                        if let description = choice.description {
                            Text(description)
                        }
                    }
                }
            } label: {
                Text(ComposerPickerL10n.hostLabel(descriptor.label))
                if let current, let label = choices.first(where: { $0.id == current })?.label {
                    Text(ComposerPickerL10n.hostLabel(label))
                }
            }
        }
    }
}

/// One hairline row: Speed and options on the left, Runtime on the right.
/// RN `ThreadSettingsControls.tsx:440-475`.
struct ComposerPickerFooter: View {
    @Environment(\.goatPalette) private var palette
    @Binding var state: ComposerPickerState

    var body: some View {
        HStack(spacing: 8) {
            if state.showsSpeedControl, let speed = state.speedMenu {
                let speedLabel = ComposerPickerL10n.hostLabel(speed.choices.first { $0.id == speed.currentID }?.label ?? "")
                ComposerSpeedMenu(state: $state) {
                    trigger(label: speedLabel, accessibility: ComposerPickerL10n.speed(speedLabel)) {
                        ComposerSpeedGlyph(level: speed.level, size: 12)
                    }
                }
            }
            if state.showsFooterOptionsMenu {
                ComposerOptionsMenu(state: $state) {
                    trigger(label: state.optionsFooterLabel, accessibility: ComposerPickerL10n.options(state.optionsFooterLabel), showsIcon: false) {
                        EmptyView()
                    }
                }
            }
            Spacer(minLength: 0)
            if state.isRuntimeEditable {
                ComposerRuntimeMenu(state: $state) {
                    trigger(label: state.runtimeLabel, accessibility: ComposerPickerL10n.runtime(state.runtimeLabel)) {
                        Image(systemName: "checkmark.shield")
                            .font(.system(size: 13, weight: .medium))
                            .foregroundStyle(palette.iconMuted.color)
                    }
                }
            } else if state.showsReadOnlyRuntime {
                trigger(
                    label: state.runtimeLabel,
                    accessibility: ComposerPickerL10n.runtime(state.runtimeLabel),
                    interactive: false
                ) {
                    Image(systemName: "checkmark.shield")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                }
            }
        }
        .padding(.horizontal, 8)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .overlay(alignment: .top) {
            Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
        }
    }

    private func trigger<Icon: View>(
        label: String,
        accessibility: String,
        showsIcon: Bool = true,
        interactive: Bool = true,
        @ViewBuilder icon: () -> Icon
    ) -> some View {
        HStack(spacing: 6) {
            if showsIcon {
                icon()
            }
            Text(label)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
            if interactive {
                Image(systemName: "chevron.down")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
            }
        }
        .padding(.horizontal, 8)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibility)
        .accessibilityAddTraits(interactive ? .isButton : [])
    }
}
