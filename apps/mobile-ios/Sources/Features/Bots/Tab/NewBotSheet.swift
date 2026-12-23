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
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let unavailable = model.localizedUnavailableReason(locale: effectiveLocale), !model.busy {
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
                    Text(BotL10n.botOwnConversation(effectiveLocale))
                        .font(.system(size: 15))
                        .foregroundStyle(palette.foregroundMuted.color)
                    machineRow
                    Text(BotL10n.botName(effectiveLocale))
                        .font(.system(size: 15))
                        .foregroundStyle(palette.foreground.color)
                    TextField(BotL10n.botName(effectiveLocale), text: nameBinding)
                        .textFieldStyle(.plain)
                        .font(.system(size: 16))
                        .padding(12)
                        .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .disabled(model.busy)
                        .focused($nameFocused)
                        .onChange(of: nameFocused) { _, focused in
                            if !focused { model.noteNameBlur() }
                        }
                        .accessibilityLabel(BotL10n.botName(effectiveLocale))
                        .accessibilityHint(model.nameMissing ? BotL10n.botNeedsName(effectiveLocale) : "")
                    if model.nameMissing {
                        Text(BotL10n.botNeedsName(effectiveLocale))
                            .font(.system(size: 13))
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    avatar
                    NewBotModelRow(model: model, locale: effectiveLocale)
                    Button {
                        model.moreOpen.toggle()
                    } label: {
                        HStack(spacing: 4) {
                            Image(systemName: model.moreOpen ? "chevron.down" : "chevron.right")
                                .font(.system(size: 12, weight: .semibold))
                            Text(BotL10n.moreOptions(effectiveLocale))
                                .font(.system(size: 15))
                        }
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(minHeight: 44)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(BotL10n.moreOptions(effectiveLocale))
                    if model.moreOpen {
                        Text(BotL10n.purpose(effectiveLocale))
                            .font(.system(size: 15))
                            .foregroundStyle(palette.foreground.color)
                        TextField(BotL10n.purposePrompt(effectiveLocale), text: purposeBinding, axis: .vertical)
                            .lineLimit(4...8)
                            .textFieldStyle(.plain)
                            .font(.system(size: 16))
                            .padding(12)
                            .frame(minHeight: 120, alignment: .topLeading)
                            .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .disabled(model.busy)
                            .accessibilityLabel(BotL10n.purpose(effectiveLocale))
                    }
                }
                .padding(20)
            }
            .background(palette.sheet.color)
            .navigationTitle(GoatL10n.string(.botsNew, locale: effectiveLocale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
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
                    Button(model.localizedCreateLabel(locale: effectiveLocale), action: onSubmit)
                        .disabled(!model.canSubmit)
                        .accessibilityValue(model.localizedUnavailableReason(locale: effectiveLocale) ?? "")
                        .tint(palette.foreground.color)
                }
            }
        }
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
        .task(id: model.machineID) { await model.loadModels() }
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
        if let notice = model.localizedNoTargetNotice(locale: effectiveLocale) {
            VStack(alignment: .leading, spacing: 8) {
                Text(notice)
                    .font(.system(size: 14))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                if model.canChooseAlternateMachineWhenBlocked {
                    Button {
                        model.choosingMachine.toggle()
                    } label: {
                        Text(BotL10n.chooseMachine(effectiveLocale))
                            .font(.system(size: 15, weight: .medium))
                            .foregroundStyle(palette.foreground.color)
                            .frame(minHeight: 44, alignment: .leading)
                    }
                    .buttonStyle(.plain)
                    if model.choosingMachine {
                        machineChoiceList(locale: effectiveLocale)
                    }
                }
            }
        } else {
            HStack(spacing: 8) {
                Text(BotL10n.runsOn(effectiveLocale))
                    .font(.system(size: 15))
                    .foregroundStyle(palette.foregroundMuted.color)
                Spacer(minLength: 8)
                if model.isHubTarget {
                    Text(BotL10n.hub(effectiveLocale))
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
                machineChoiceList(locale: effectiveLocale)
            }
        }
    }

    @ViewBuilder
    private func machineChoiceList(locale: Locale) -> some View {
        ForEach(model.onlineMachines) { machine in
            Button {
                model.selectMachine(machine)
            } label: {
                HStack(spacing: 8) {
                    Text(machine.name)
                        .font(.system(size: 15, weight: machine.id == model.machineID ? .semibold : .regular))
                        .foregroundStyle(palette.foreground.color)
                    if machine.isHub {
                        Text(BotL10n.hub(locale))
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
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        return VStack(spacing: 8) {
            if let path = model.imagePath, let look = model.look {
                let machineID = model.machineID
                BotPicture(path: path, size: 80) { try await look.loadPicture(machineID, $0) }
            } else {
                BotPresetFace(preset: model.preset, colorHex: model.colorHex, size: 80)
            }
            NewBotPictureActions(model: model, locale: effectiveLocale)
            if model.imagePath == nil { faceChoices(effectiveLocale) }
        }
    }

    private func faceChoices(_ effectiveLocale: Locale) -> some View {
        VStack(spacing: 8) {
            // RN Shuffle is plain foreground text (MobileBotProfileSheet.tsx:393-401), not a tinted link.
            Button {
                model.shuffle(seed: UUID().uuidString)
            } label: {
                Text(BotL10n.shuffle(effectiveLocale))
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
                    .accessibilityLabel(BotL10n.faceShape(preset.id, fallback: preset.accessibilityLabel, effectiveLocale))
                }
            }
            NewBotColorRow(model: model, locale: effectiveLocale)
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
