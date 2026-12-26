import SwiftUI

/// Makes a bot picture from words on the bot's computer. Used by the New bot sheet and the member editor.
struct BotAvatarGeneratorSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @Bindable var model: BotAvatarGeneratorModel

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        NavigationStack {
            Form {
                if let models = model.imageModels {
                    if models.isEmpty {
                        Text(BotL10n.imageGeneratorNeeded(effectiveLocale)).foregroundStyle(palette.foregroundMuted.color)
                    } else {
                        choices(models)
                        if let candidate = model.candidate { preview(candidate) }
                    }
                } else if model.error == nil {
                    ProgressView().frame(maxWidth: .infinity)
                }
                if let error = model.error {
                    Text(error).font(.footnote).foregroundStyle(palette.danger.color)
                    if model.imageModels == nil {
                        Button(BotL10n.tryAgain(effectiveLocale)) { Task { await model.load() } }
                    }
                }
            }
            .tint(palette.foreground.color)
            .scrollContentBackground(.hidden)
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle(BotL10n.generateWithAI(effectiveLocale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionCancel, locale: effectiveLocale)) { dismiss() }
                }
            }
        }
        .modifier(AIDataConsentPrompt(scope: model.aiDataScope))
        .task { await model.load() }
        .onChange(of: model.isDone) { _, done in if done { dismiss() } }
        .onDisappear { model.close() }
    }

    private func choices(_ models: [String]) -> some View {
        Section {
            TextField(BotL10n.describeBotFace(effectiveLocale), text: $model.prompt, axis: .vertical)
            Picker(BotL10n.style(effectiveLocale), selection: $model.style) {
                ForEach(SettingsBotAvatarGeneration.Style.allCases) { Text(BotL10n.avatarStyle($0, effectiveLocale)).tag($0) }
            }
            if models.count > 1 {
                Picker(BotL10n.imageModel(effectiveLocale), selection: $model.selectedModel) {
                    Text(BotL10n.automatic(effectiveLocale)).tag(String?.none)
                    ForEach(models, id: \.self) { Text($0).tag(Optional($0)) }
                }
            }
            Button { Task { await model.generate() } } label: {
                HStack {
                    Text(generateTitle)
                    if model.isWorking {
                        Spacer()
                        ProgressView()
                    }
                }
            }
        }
        .disabled(model.isWorking)
    }

    private var generateTitle: String {
        if model.isWorking { return BotL10n.generating(effectiveLocale) }
        return model.candidate == nil ? BotL10n.generate(effectiveLocale) : BotL10n.regenerate(effectiveLocale)
    }

    private func preview(_ candidate: SettingsBotAvatarCandidate) -> some View {
        Section {
            BotPicture(path: candidate.previewURL, size: 120, load: model.loadPreview)
                .frame(maxWidth: .infinity)
            Button(BotL10n.useThisImage(effectiveLocale)) { Task { await model.use() } }
                .disabled(model.isWorking)
        }
    }
}

/// A picture on the bot's computer, cut to a circle.
struct BotPicture: View {
    @Environment(\.goatPalette) private var palette
    let path: String
    let size: CGFloat
    let load: (String) async throws -> Data
    @State private var image: Image?
    @State private var failed = false

    var body: some View {
        Group {
            if let image {
                image.resizable().scaledToFill()
            } else if failed {
                Image(systemName: "photo").foregroundStyle(palette.iconMuted.color)
            } else {
                ProgressView()
            }
        }
        .frame(width: size, height: size)
        .background(palette.recessedTray.color)
        .clipShape(Circle())
        .accessibilityHidden(true)
        .task(id: path) {
            image = nil
            failed = false
            let loaded = (try? await load(path)).flatMap(Self.image)
            guard !Task.isCancelled else { return }
            image = loaded
            failed = loaded == nil
        }
    }

    private static func image(_ data: Data) -> Image? {
        #if canImport(UIKit)
        UIImage(data: data).map(Image.init(uiImage:))
        #else
        NSImage(data: data).map(Image.init(nsImage:))
        #endif
    }
}

extension BotL10n {
    static func avatarStyle(_ style: SettingsBotAvatarGeneration.Style, _ l: Locale) -> String {
        switch style {
        case .minimal:
            text(l, en: "Minimal mascot", de: "Minimal-Maskottchen", es: "Mascota minimal", fr: "Mascotte minimal", ja: "ミニマル",
                 ko: "미니멀 마스코트", ptBR: "Mascote minimalista", ru: "Минимал-маскот", zh: "极简吉祥物")
        case .soft3d:
            text(l, en: "Soft 3D", de: "Soft 3D", es: "3D suave", fr: "3D douce", ja: "ソフト 3D",
                 ko: "소프트 3D", ptBR: "3D suave", ru: "Мягкий 3D", zh: "柔和 3D")
        case .pixel:
            text(l, en: "Pixel art", de: "Pixel-Art", es: "Pixel art", fr: "Pixel art", ja: "ドット絵",
                 ko: "픽셀 아트", ptBR: "Pixel art", ru: "Пиксель-арт", zh: "像素风")
        case .ink:
            text(l, en: "Ink line", de: "Tuschelinie", es: "Línea de tinta", fr: "Encre", ja: "インク線画",
                 ko: "잉크 라인", ptBR: "Traço de tinta", ru: "Тушь", zh: "墨线")
        case .watercolor:
            text(l, en: "Watercolor", de: "Aquarell", es: "Acuarela", fr: "Aquarelle", ja: "水彩",
                 ko: "수채화", ptBR: "Aquarela", ru: "Акварель", zh: "水彩")
        }
    }
}
