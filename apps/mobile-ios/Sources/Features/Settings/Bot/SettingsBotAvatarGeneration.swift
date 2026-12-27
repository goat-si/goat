import SwiftUI

// RN: MobileBotProfileSheet.tsx:110-115, 153-182, 437-500.
struct SettingsBotAvatarGeneration: View {
    @Environment(\.locale) private var locale
    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    @Bindable var model: SettingsBotProfileModel
    let name: String
    @Binding var avatarPath: String?
    @State private var prompt = ""
    @State private var style = Style.minimal
    @State private var selectedModel: String?
    @State private var candidate: SettingsBotAvatarCandidate?

    enum Style: String, CaseIterable, Identifiable {
        case minimal = "Minimal mascot", soft3d = "Soft 3D", pixel = "Pixel art", ink = "Ink line", watercolor = "Watercolor"
        var id: String { rawValue }
        var suffix: String {
            switch self {
            case .minimal: "minimal clean character mascot portrait, centered, plain neutral background, crisp vector lines, no text"
            case .soft3d: "soft matte 3D character avatar portrait, studio lighting, centered, subtle neutral backdrop, no text"
            case .pixel: "crisp 16-bit pixel art character avatar, centered square portrait, clean background, no text"
            case .ink: "minimal editorial ink line illustration avatar portrait, expressive face, clean background, no text"
            case .watercolor: "gentle watercolor character avatar portrait, clean edges, centered, light neutral background, no text"
            }
        }
    }
    private func styleLabel(_ style: Style) -> String {
        switch style {
        case .minimal: GoatL10n.sourceText("Minimal mascot", locale: copyLocale)
        case .soft3d: GoatL10n.sourceText("Soft 3D", locale: copyLocale)
        case .pixel: GoatL10n.sourceText("Pixel art", locale: copyLocale)
        case .ink: GoatL10n.sourceText("Ink line", locale: copyLocale)
        case .watercolor: GoatL10n.sourceText("Watercolor", locale: copyLocale)
        }
    }

    var body: some View {
        if let snapshot = model.snapshot {
            Section(GoatL10n.sourceText("Generate bot face", locale: copyLocale)) {
                if snapshot.imageModels.isEmpty {
                    Text(GoatL10n.sourceText("Configure an image generator in Settings → Providers to generate bot avatars.", locale: copyLocale))
                } else {
                    Picker(GoatL10n.sourceText("Style", locale: copyLocale), selection: $style) { ForEach(Style.allCases) { Text(styleLabel($0)).tag($0) } }
                    TextField(GoatL10n.sourceText("Describe the bot face", locale: copyLocale), text: $prompt)
                    if snapshot.imageModels.count > 1 {
                        Picker(GoatL10n.sourceText("Image model", locale: copyLocale), selection: $selectedModel) {
                            Text(GoatL10n.sourceText("Default", locale: copyLocale)).tag(Optional<String>.none)
                            ForEach(snapshot.imageModels, id: \.self) { Text($0).tag(Optional($0)) }
                        }
                    }
                    Button(candidate == nil ? GoatL10n.sourceText("Generate", locale: copyLocale) : GoatL10n.sourceText("Regenerate", locale: copyLocale)) {
                        let subject = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
                        let description = subject.isEmpty ? "\(name.isEmpty ? "assistant" : name) bot character" : subject
                        Task { candidate = await model.generateAvatar(prompt: "\(description), \(style.suffix)", model: selectedModel) }
                    }.disabled(model.busy)
                    if let candidate {
                        SettingsBotAvatarPreview(model: model, path: candidate.previewURL, size: 96)
                        Button(GoatL10n.sourceText("Apply as bot face", locale: copyLocale)) {
                            Task {
                                if let path = await model.adoptAvatar(mediaID: candidate.mediaID) {
                                    avatarPath = path; self.candidate = nil
                                }
                            }
                        }.disabled(model.busy)
                        Button(GoatL10n.sourceText("Discard", locale: copyLocale)) { self.candidate = nil }.disabled(model.busy)
                    }
                }
            }
        }
    }
}
