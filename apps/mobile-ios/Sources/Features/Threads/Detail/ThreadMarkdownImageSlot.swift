import SwiftUI

/// The frame of one feed image. It is 16:9 and at most 480pt wide in every state, so loading, drawing, failing and
/// retrying never move the feed (RN's placeholder frame, `components/markdown/MarkdownImage.tsx:208-210`).
struct ThreadMarkdownImageSlot: View {
    static let maxWidth: CGFloat = 480

    enum Phase {
        case loading, loaded(GoatCachedImage), svg(URL), failed, retrying
    }

    @Environment(\.goatPalette) private var palette
    let phase: Phase
    var onLoaded: () -> Void = {}
    var onFailed: () -> Void = {}

    var body: some View {
        Color.clear
            .aspectRatio(16.0 / 9.0, contentMode: .fit)
            .frame(maxWidth: Self.maxWidth)
            .overlay(alignment: .leading) { content }
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .contentShape(Rectangle())
    }

    @ViewBuilder
    private var content: some View {
        switch phase {
        case .loading:
            ProgressView()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(ThreadRNFeedStyle.mdCodeBg(for: palette).color)
        case .loaded(let image):
            // A picture smaller than the frame keeps its own size.
            image.swiftUIImage
                .resizable()
                .scaledToFit()
                .frame(maxWidth: image.pixelSize.width, maxHeight: image.pixelSize.height)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .onAppear(perform: onLoaded)
        case .svg(let url):
            ThreadSafeSVGImage(url: url, onLoaded: onLoaded, onFailed: onFailed)
                .allowsHitTesting(false)
        case .failed:
            ThreadMarkdownImageUnavailableView(retrying: false, fillsFrame: true)
        case .retrying:
            ThreadMarkdownImageUnavailableView(retrying: true, fillsFrame: true)
        }
    }
}
