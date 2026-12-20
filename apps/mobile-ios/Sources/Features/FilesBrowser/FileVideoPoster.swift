import AVFoundation
import CoreGraphics
import Foundation
import Observation

// AVAssetImageGenerator supports cancelling outstanding asynchronous requests from another thread.
private final class CancellableVideoImageGenerator: @unchecked Sendable {
    let generator: AVAssetImageGenerator

    init(url: URL) {
        generator = AVAssetImageGenerator(asset: AVURLAsset(url: url))
        generator.appliesPreferredTrackTransform = true
    }
}

/// Loads the first displayed frame without starting the player.
@Observable
@MainActor
final class FileVideoPoster {
    private(set) var image: CGImage?

    var aspectRatio: Double {
        guard let image, image.height > 0 else { return 16.0 / 9.0 }
        return FileVideoPlaybackController.clampVideoAspectRatio(Double(image.width) / Double(image.height))
    }

    func load(resolveURL: () async throws -> URL) async {
        image = nil
        do {
            let url = try await resolveURL()
            try Task.checkCancellation()
            let generator = CancellableVideoImageGenerator(url: url)
            let result = try await withTaskCancellationHandler {
                try await generator.generator.image(at: .zero)
            } onCancel: {
                generator.generator.cancelAllCGImageGeneration()
            }
            try Task.checkCancellation()
            image = result.image
        } catch {
            // The play action still resolves the URL independently and exposes playback errors.
        }
    }
}
