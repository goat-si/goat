import SwiftUI

// RN: useMobileBotAvatarActions.ts:180-244; MobileBotProfileSheet.tsx:323-343,489-500.
struct SettingsBotAvatarPreview: View {
    @Environment(\.locale) private var locale
    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    let model: SettingsBotProfileModel
    let path: String
    let size: CGFloat
    var crop: String = "circle"
    @Environment(\.displayScale) private var displayScale
    @State private var picture: GoatCachedImage?
    @State private var failed = false
    var body: some View {
        Group {
            if let picture { picture.swiftUIImage.resizable().scaledToFill() }
            else if failed { Text(GoatL10n.sourceText("Image unavailable", locale: copyLocale)) }
            else { ProgressView() }
        }
        .frame(width: size, height: size)
        .clipShape(RoundedRectangle(cornerRadius: crop == "circle" ? size / 2 : crop == "rounded" ? size / 5 : 0))
        .task(id: path) {
            picture = nil; failed = false
            do {
                let data = try await model.loadAvatar(path: path)
                let fill = GoatPictureSize.filling(side: Int((size * displayScale).rounded(.up)))
                let decoded = await GoatImageCache.shared.decode(data: data, maxPixelDimension: fill.longerSide(of: data))
                // Another picture was chosen meanwhile.
                guard !Task.isCancelled else { return }
                picture = decoded
                failed = decoded == nil
            } catch { if !Task.isCancelled { failed = true } }
        }
    }
}
