import SwiftUI

/// RN `GoatImageViewerController.swift:10-12,122-181,525-535`: zoom, pan and swipe to close.
struct FullScreenFileImage: View {
    @Environment(\.locale) private var locale
    let state: FileScreenViewModel.State
    let close: () -> Void
    let retry: () -> Void
    @State private var scale: CGFloat = 1
    @State private var offset: CGSize = .zero
    @GestureState private var magnification: CGFloat = 1
    @GestureState private var translation: CGSize = .zero

    var body: some View {
        ZStack(alignment: .topTrailing) {
            Color.black.ignoresSafeArea()
            Group {
                switch state {
                case .loading: ProgressView(GoatL10n.sourceText("Preparing image preview…", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))).tint(.white)
                case .image(let data): image(data)
                case .failed(let message): failure(FilePreviewFailureView.localizedMessage(message, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                default: failure(GoatL10n.sourceText("The image could not be rendered.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                }
            }.foregroundStyle(.white).frame(maxWidth: .infinity, maxHeight: .infinity)
            Button(action: close) { Image(systemName: "xmark.circle.fill").font(.title).padding() }
                .foregroundStyle(.white).accessibilityLabel(GoatL10n.sourceText("Close preview", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        }
    }

    /// Every pixel is kept, because the picture can be zoomed to five times its size.
    private func image(_ data: Data) -> some View {
        GoatOffMainImage(data: data, size: .full) { zoomable($0) } failed: { failure(GoatL10n.sourceText("The image could not be rendered.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) }
            .tint(.white)
    }

    private func zoomable(_ image: Image) -> some View {
        image.resizable().scaledToFit()
            .scaleEffect(max(1, min(5, scale * magnification)))
            .offset(x: offset.width + translation.width, y: offset.height + translation.height)
            .gesture(MagnificationGesture().updating($magnification) { value, state, _ in state = value }
                .onEnded { value in
                    scale = max(1, min(5, scale * value))
                    if scale == 1 { offset = .zero }
                })
            .simultaneousGesture(DragGesture().updating($translation) { value, state, _ in state = value.translation }
                .onEnded { value in
                    if scale <= 1 {
                        if abs(value.translation.height) > 100 { close() }
                        offset = .zero
                    } else {
                        offset.width += value.translation.width
                        offset.height += value.translation.height
                    }
                })
            .onTapGesture(count: 2) { scale = scale > 1 ? 1 : 2; offset = .zero }
    }

    private func failure(_ message: String) -> some View {
        VStack(spacing: 12) {
            Text(GoatL10n.sourceText("Image unavailable", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))).font(.headline)
            Text(message)
            Button(GoatL10n.sourceText("Retry image", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), action: retry)
        }.padding()
    }
}

/// A picture that is decoded off the main thread. The one on screen stays while the same bytes are decoded at another size.
struct GoatOffMainImage<Loaded: View, Failed: View>: View {
    private struct Request: Equatable {
        let data: Data
        let size: GoatPictureSize
    }

    let data: Data
    let size: GoatPictureSize
    @ViewBuilder let loaded: (Image) -> Loaded
    @ViewBuilder let failed: () -> Failed
    @State private var shown: (data: Data, image: GoatCachedImage?)?

    var body: some View {
        Group {
            if let shown, shown.data == data {
                if let image = shown.image { loaded(image.swiftUIImage) } else { failed() }
            } else {
                ProgressView()
            }
        }
        .task(id: Request(data: data, size: size)) {
            let image = await GoatImageCache.shared.decode(data: data, maxPixelDimension: size.longerSide(of: data))
            guard !Task.isCancelled else { return }
            shown = (data, image)
        }
    }
}
