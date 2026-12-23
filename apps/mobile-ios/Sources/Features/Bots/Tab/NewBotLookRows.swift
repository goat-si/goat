import SwiftUI

/// The New bot sheet's model, colour and picture (RN BotsTabNewBotSheet.tsx, Android BotsNewBotSheet.kt).
struct NewBotModelRow: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: NewBotSheetModel
    let locale: Locale

    var body: some View {
        if !model.modelChoices.isEmpty {
            NewBotChoiceRow(title: BotL10n.model(locale)) {
                Picker(BotL10n.model(locale), selection: $model.modelChoiceID) {
                    Text(defaultTitle).tag(String?.none)
                    ForEach(model.modelChoices) { choice in
                        Text("\(choice.label) · \(choice.providerLabel)").tag(Optional(choice.id))
                    }
                }
            }
            .disabled(model.busy)
        } else if model.modelsFailed {
            NewBotChoiceRow(title: BotL10n.model(locale)) {
                Button(BotL10n.tryAgain(locale)) { Task { await model.loadModels() } }
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            }
            .disabled(model.busy)
        }
    }

    private var defaultTitle: String {
        guard let usual = model.defaultModel else { return BotL10n.automatic(locale) }
        return "\(BotL10n.automatic(locale)) · \(usual.label)"
    }
}

struct NewBotColorRow: View {
    @Bindable var model: NewBotSheetModel
    let locale: Locale

    var body: some View {
        NewBotChoiceRow(title: BotL10n.color(locale)) {
            Picker(BotL10n.color(locale), selection: Binding(
                get: { SettingsBotColorOption.selection(model.colorHex) }, set: { model.selectColor($0) }
            )) {
                if SettingsBotColorOption.preset(for: model.colorHex) == nil {
                    Text(GoatBotParityCopy(locale).customColor).tag(model.colorHex)
                }
                ForEach(SettingsBotColorOption.all, id: \.value) { Text(BotL10n.faceColor($0.name, locale)).tag($0.value) }
            }
        }
        .disabled(model.busy)
    }
}

/// A label with its menu at the trailing edge.
private struct NewBotChoiceRow<Menu: View>: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    @ViewBuilder let menu: Menu

    var body: some View {
        HStack(spacing: 8) {
            Text(title)
                .font(.system(size: 15))
                .foregroundStyle(palette.foreground.color)
                .accessibilityHidden(true)
            menu
                .labelsHidden()
                .pickerStyle(.menu)
                .tint(palette.foreground.color)
                .lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .trailing)
        }
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
    }
}

/// Choose a photo or have one made, and go back to a drawn face.
struct NewBotPictureActions: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: NewBotSheetModel
    let locale: Locale
    @State private var generator: BotAvatarGeneratorModel?
    #if os(iOS)
    @State private var isChoosingPhoto = false
    #endif

    private var copy: GoatBotParityCopy { GoatBotParityCopy(locale) }

    var body: some View {
        if model.look != nil, !model.machineID.isEmpty {
            VStack(spacing: 4) {
                if model.imagePath != nil {
                    action(copy.useFace) { model.removePicture() }
                }
                HStack(spacing: 8) {
                    #if os(iOS)
                    action(copy.choosePhoto) { isChoosingPhoto = true }
                    #endif
                    action(BotL10n.generateWithAI(locale)) { generator = model.makeGenerator() }
                }
                if model.isPreparingPicture, model.imagePath != nil { ProgressView() }
                if let error = model.pictureError {
                    Text(error)
                        .font(.system(size: 13))
                        .foregroundStyle(palette.danger.color)
                }
            }
            .frame(maxWidth: .infinity)
            .disabled(model.busy || model.isPreparingPicture)
            .sheet(item: $generator) { generator in
                BotAvatarGeneratorSheet(model: generator).environment(\.goatPalette, palette)
            }
            #if os(iOS)
            .sheet(isPresented: $isChoosingPhoto) {
                SettingsBotPhotoPicker { data in
                    Task { await model.uploadPhoto(data, unreadable: copy.photoFailed) }
                }
            }
            #endif
        }
    }

    private func action(_ title: String, perform: @escaping () -> Void) -> some View {
        Button(action: perform) {
            Text(title)
                .font(.system(size: 15))
                .foregroundStyle(palette.foreground.color)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .padding(.horizontal, 12)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}
