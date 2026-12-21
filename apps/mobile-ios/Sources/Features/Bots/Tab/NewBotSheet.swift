import SwiftUI

/// New bot page sheet. RN MobileBotProfileSheet create mode and MobileBotCreationForm.
struct NewBotSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @FocusState private var nameFocused: Bool
    @Bindable var model: NewBotSheetModel
    let onCancel: () -> Void
    let onSubmit: () -> Void

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let unavailable = model.unavailableReason, !model.busy {
                        Text(unavailable)
                            .font(.system(size: 13))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .frame(maxWidth: .infinity, alignment: .trailing)
                            .accessibilityHidden(true)
                    }
                    if let errorText = model.errorText {
                        Text(errorText)
                            .font(.system(size: 13))
                            .foregroundStyle(palette.danger.color)
                            .accessibilityAddTraits(.isStaticText)
                    }
                    Text("The bot gets its own conversation.")
                        .font(.system(size: 15))
                        .foregroundStyle(palette.foregroundMuted.color)
                    machineRow
                    Text("Name")
                        .font(.system(size: 15))
                        .foregroundStyle(palette.foreground.color)
                    TextField("Name", text: nameBinding)
                        .textFieldStyle(.plain)
                        .font(.system(size: 16))
                        .padding(12)
                        .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .disabled(model.busy)
                        .focused($nameFocused)
                        .onChange(of: nameFocused) { _, focused in
                            if !focused { model.noteNameBlur() }
                        }
                        .accessibilityLabel("Name")
                        .accessibilityHint(model.nameMissing ? "The bot needs a name." : "")
                    if model.nameMissing {
                        Text("The bot needs a name.")
                            .font(.system(size: 13))
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    avatar
                    Button {
                        model.moreOpen.toggle()
                    } label: {
                        HStack(spacing: 4) {
                            Image(systemName: model.moreOpen ? "chevron.down" : "chevron.right")
                                .font(.system(size: 12, weight: .semibold))
                            Text("More")
                                .font(.system(size: 15))
                        }
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(minHeight: 44)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("More")
                    if model.moreOpen {
                        Text("Purpose")
                            .font(.system(size: 15))
                            .foregroundStyle(palette.foreground.color)
                        TextField("What should this bot help with?", text: purposeBinding, axis: .vertical)
                            .lineLimit(4...8)
                            .textFieldStyle(.plain)
                            .font(.system(size: 16))
                            .padding(12)
                            .frame(minHeight: 120, alignment: .topLeading)
                            .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .disabled(model.busy)
                            .accessibilityLabel("Purpose")
                    }
                }
                .padding(20)
            }
            .background(palette.sheet.color)
            .navigationTitle(
                GoatL10n.string(.botsNew, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
            )
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), action: onCancel)
                        .disabled(model.busy)
                        .tint(palette.foreground.color)
                }
                // RN header title, text-base semibold foreground (MobileBotProfileSheet.tsx:233-235).
                ToolbarItem(placement: .principal) {
                    Text(GoatL10n.string(.botsNew, locale: effectiveLocale))
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                        .accessibilityAddTraits(.isHeader)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(model.createLabel, action: onSubmit)
                        .disabled(!model.canSubmit)
                        .accessibilityValue(model.unavailableReason ?? "")
                        .tint(palette.foreground.color)
                }
            }
        }
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
    }

    private var nameBinding: Binding<String> {
        Binding(
            get: { model.name },
            set: { model.noteNameChange($0) }
        )
    }

    private var purposeBinding: Binding<String> {
        Binding(
            get: { model.purpose },
            set: { model.notePurpose($0) }
        )
    }

    @ViewBuilder
    private var machineRow: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let isKorean = GoatSupportedLocale.resolve(from: effectiveLocale) == .ko
        if let notice = model.localizedHubBlockNotice(locale: effectiveLocale) ?? model.noTargetNotice {
            VStack(alignment: .leading, spacing: 8) {
                Text(notice)
                    .font(.system(size: 14))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                if model.canChooseAlternateMachineWhenBlocked {
                    Button {
                        model.choosingMachine.toggle()
                    } label: {
                        Text(isKorean ? "컴퓨터 선택" : "Choose machine")
                            .font(.system(size: 15, weight: .medium))
                            .foregroundStyle(palette.foreground.color)
                            .frame(minHeight: 44, alignment: .leading)
                    }
                    .buttonStyle(.plain)
                    if model.choosingMachine {
                        machineChoiceList(isKorean: isKorean)
                    }
                }
            }
        } else {
            HStack(spacing: 8) {
                Text(isKorean ? "실행 위치" : "Runs on")
                    .font(.system(size: 15))
                    .foregroundStyle(palette.foregroundMuted.color)
                Spacer(minLength: 8)
                if model.isHubTarget {
                    Text(isKorean ? "허브" : "Hub")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(palette.recessedTray.color, in: Capsule())
                        .overlay(
                            Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                        )
                }
                Button {
                    guard model.machinePickerEnabled else { return }
                    model.choosingMachine.toggle()
                } label: {
                    Text(model.machineName)
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(model.machinePickerEnabled ? palette.foreground.color : palette.foregroundMuted.color)
                }
                .buttonStyle(.plain)
                .disabled(!model.machinePickerEnabled)
                .frame(minHeight: 48)
            }
            if model.choosingMachine {
                machineChoiceList(isKorean: isKorean)
            }
        }
    }

    @ViewBuilder
    private func machineChoiceList(isKorean: Bool) -> some View {
        ForEach(model.onlineMachines) { machine in
            Button {
                model.selectMachine(machine)
            } label: {
                HStack(spacing: 8) {
                    Text(machine.name)
                        .font(.system(size: 15, weight: machine.id == model.machineID ? .semibold : .regular))
                        .foregroundStyle(palette.foreground.color)
                    if machine.isHub {
                        Text(isKorean ? "허브" : "Hub")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(palette.recessedTray.color, in: Capsule())
                    }
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .frame(minHeight: 44)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
    }

    private var avatar: some View {
        VStack(spacing: 8) {
            BotPresetFace(preset: model.preset, colorHex: model.colorHex, size: 80)
            // RN Shuffle is plain foreground text (MobileBotProfileSheet.tsx:393-401), not a tinted link.
            Button {
                model.shuffle(seed: UUID().uuidString)
            } label: {
                Text("Shuffle")
                    .foregroundStyle(palette.foreground.color)
                    .frame(minHeight: 44)
                    .padding(.horizontal, 12)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(model.busy)
            LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 4), count: 4), spacing: 4) {
                ForEach(Array(BotFacePresets.shapes.enumerated()), id: \.offset) { index, preset in
                    Button {
                        model.selectShape(index)
                    } label: {
                        BotPresetFace(preset: preset, colorHex: model.colorHex, size: 40)
                            .frame(width: 48, height: 48)
                            .overlay(
                                Circle().strokeBorder(
                                    index == model.shapeIndex ? palette.foreground.color : Color.clear,
                                    lineWidth: 2
                                )
                            )
                    }
                    .buttonStyle(.plain)
                    .disabled(model.busy)
                    .accessibilityLabel(preset.accessibilityLabel)
                }
            }
        }
    }
}

struct BotPresetFace: View {
    @Environment(\.goatPalette) private var palette
    let preset: BotFacePreset
    let colorHex: String
    let size: CGFloat
    var eyeColor: Color? = nil

    var body: some View {
        let rgb = BotFacePresets.rgb(hex: colorHex)
        let scale = size / 40
        ZStack(alignment: .topLeading) {
            BotFaceShape(svg: preset.body)
                .fill(Color(red: rgb.red, green: rgb.green, blue: rgb.blue))
                .frame(width: size, height: size)
            eye(x: preset.leftEyeX, y: preset.leftEyeY, scale: scale)
            eye(x: preset.rightEyeX, y: preset.rightEyeY, scale: scale)
        }
        .frame(width: size, height: size, alignment: .topLeading)
        .accessibilityHidden(true)
    }

    private func eye(x: Double, y: Double, scale: CGFloat) -> some View {
        let width = 3.2 * scale
        let height = 6.6 * scale
        let centerX = (x + 1.6) * scale
        let centerY = (y + 3.3) * scale
        return Capsule()
            .fill(eyeColor ?? palette.screen.color)
            .frame(width: width, height: height)
            .offset(x: centerX - width / 2, y: centerY - height / 2)
    }
}
