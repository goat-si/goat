import SwiftUI

/// Draws a cached image, and plays it when it is an animated GIF. Use it in place of `image.swiftUIImage.resizable()`.
///
/// It plays only while it is on screen, decodes one frame at a time off the main thread, and shows the first frame while
/// Reduce Motion is on.
public struct GoatAnimatedImageView: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private let image: GoatCachedImage
    private let isPlaying: Bool
    @State private var frame: Frame?

    private struct Frame {
        let animation: ObjectIdentifier
        let image: CGImage
    }

    private struct Playback: Equatable {
        let animation: ObjectIdentifier?
        let isPlaying: Bool
    }

    public init(image: GoatCachedImage, isPlaying: Bool = true) {
        self.image = image
        self.isPlaying = isPlaying
    }

    private var animationID: ObjectIdentifier? { image.animation.map(ObjectIdentifier.init) }

    public var body: some View {
        currentImage
            .resizable()
            .task(id: Playback(animation: animationID, isPlaying: isPlaying && !reduceMotion)) {
                guard isPlaying, !reduceMotion, let animation = image.animation else {
                    frame = nil
                    return
                }
                await play(animation)
            }
    }

    private var currentImage: Image {
        guard let frame, frame.animation == animationID else { return image.swiftUIImage }
        return Image(decorative: frame.image, scale: 1)
    }

    private func play(_ animation: GoatImageAnimation) async {
        let start = ContinuousClock.now
        while !Task.isCancelled {
            let position = animation.position(at: (ContinuousClock.now - start) / .seconds(1))
            let decoded = await Task.detached(priority: .userInitiated) { animation.frame(at: position.index) }.value
            guard !Task.isCancelled else { return }
            if let decoded { frame = Frame(animation: ObjectIdentifier(animation), image: decoded) }
            guard let end = position.end else { return }
            try? await Task.sleep(until: start + .seconds(end), clock: .continuous)
        }
    }
}
