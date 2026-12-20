import Foundation
#if canImport(CoreGraphics) && canImport(ImageIO) && canImport(UniformTypeIdentifiers)
import CoreGraphics
import ImageIO
import UniformTypeIdentifiers
#endif

/// Deterministic RN-matched preview fixtures for Media Studio.
public enum MediaStudioPreviewFixtures {
    public static let sampleCapabilities: MediaCapabilitiesResponse = MediaCapabilitiesResponse(
        models: [
            MediaModelCapability(
                provider: "codex_cli",
                modelId: "codex-cli-image",
                displayName: "Codex CLI Image",
                routeKind: .byosCli,
                configured: true,
                operations: [.generateImage, .editImage],
                aspectRatios: ["1:1", "16:9", "9:16", "4:5", "3:2"],
                resolutions: [],
                durationsSeconds: [],
                maxReferenceImages: 4,
                supportsMask: true
            ),
            MediaModelCapability(
                provider: "openai",
                modelId: "gpt-image-1",
                displayName: "GPT Image 1",
                routeKind: .byok,
                configured: true,
                operations: [.generateImage, .editImage],
                aspectRatios: ["1:1", "16:9", "9:16", "3:2"],
                resolutions: ["1024px", "1536px"],
                durationsSeconds: [],
                maxReferenceImages: 4,
                supportsMask: true
            ),
            MediaModelCapability(
                provider: "xai",
                modelId: "grok-imagine-video",
                displayName: "Grok Imagine Video",
                routeKind: .byok,
                configured: true,
                operations: [.generateVideo],
                aspectRatios: ["16:9", "9:16", "1:1"],
                resolutions: ["720p", "1080p"],
                durationsSeconds: [6, 10],
                maxReferenceImages: 2,
                supportsFirstFrame: true,
                supportsAudio: true,
                r2vMaxResolution: "720p"
            ),
            MediaModelCapability(
                provider: "google",
                modelId: "imagen-4",
                displayName: "Imagen 4",
                routeKind: .byok,
                configured: false,
                operations: [.generateImage],
                aspectRatios: ["1:1", "16:9", "9:16", "4:3", "3:4"],
                resolutions: ["1K", "2K"],
                durationsSeconds: [],
                maxReferenceImages: 4
            ),
        ],
        providers: [
            MediaProviderStatus(
                provider: "codex_cli",
                displayName: "Codex (ChatGPT)",
                routeKind: .byosCli,
                enabled: true,
                detected: true,
                hasStoredKey: false,
                cliAuth: .signedIn
            ),
            MediaProviderStatus(
                provider: "antigravity_cli",
                displayName: "Antigravity (Gemini)",
                routeKind: .byosCli,
                enabled: false,
                detected: false,
                hasStoredKey: false,
                cliAuth: .notSignedIn
            ),
            MediaProviderStatus(
                provider: "openai",
                displayName: "OpenAI",
                routeKind: .byok,
                enabled: true,
                detected: true,
                hasStoredKey: true
            ),
            MediaProviderStatus(
                provider: "xai",
                displayName: "xAI",
                routeKind: .byok,
                enabled: true,
                detected: true,
                hasStoredKey: false
            ),
            MediaProviderStatus(
                provider: "google",
                displayName: "Google Gemini",
                routeKind: .byok,
                enabled: true,
                detected: false,
                hasStoredKey: false
            ),
        ]
    )

    public static let sampleItems: [MediaLibraryItem] = [
        MediaLibraryItem(
            id: "media-01",
            kind: .image,
            operation: .generateImage,
            prompt: "Quiet landscape at dusk with low mist across basalt hills",
            provider: "codex_cli",
            model: "codex-cli-image",
            aspectRatio: "16:9",
            width: 1536,
            height: 864,
            saved: true,
            createdAtMs: 1_765_000_400_000,
            fileName: "quiet-landscape.png",
            inputPath: ".goat/media/media-01.png",
            url: "/api/media-gen/file/media-01",
            thumbUrl: "/api/media-gen/file/media-01?thumb=1",
            urlsExpireAtMs: 1_799_000_000_000,
            previewImageData: makeStudioArtworkPNG(seed: 1, aspectRatio: "16:9")
        ),
        MediaLibraryItem(
            id: "media-02",
            kind: .image,
            operation: .generateImage,
            prompt: "Paper sculpture lit from the left on a matte stone plinth",
            provider: "openai",
            model: "gpt-image-1",
            aspectRatio: "4:5",
            width: 1024,
            height: 1280,
            saved: false,
            createdAtMs: 1_765_000_300_000,
            fileName: "paper-sculpture.png",
            inputPath: ".goat/media/media-02.png",
            url: "/api/media-gen/file/media-02",
            thumbUrl: "/api/media-gen/file/media-02?thumb=1",
            urlsExpireAtMs: 1_799_000_000_000,
            previewImageData: makeStudioArtworkPNG(seed: 2, aspectRatio: "4:5")
        ),
        MediaLibraryItem(
            id: "media-03",
            kind: .image,
            operation: .editImage,
            prompt: "Soften the shadows and add warm tungsten rim light",
            provider: "openai",
            model: "gpt-image-1",
            aspectRatio: "4:5",
            width: 1024,
            height: 1280,
            saved: true,
            createdAtMs: 1_765_000_350_000,
            fileName: "paper-sculpture-edit.png",
            inputPath: ".goat/media/media-03.png",
            url: "/api/media-gen/file/media-03",
            thumbUrl: "/api/media-gen/file/media-03?thumb=1",
            urlsExpireAtMs: 1_799_000_000_000,
            sourceItemId: "media-02",
            previewImageData: makeStudioArtworkPNG(seed: 3, aspectRatio: "4:5")
        ),
        MediaLibraryItem(
            id: "media-04",
            kind: .video,
            operation: .generateVideo,
            prompt: "Night city street in rain with slow dolly forward",
            provider: "xai",
            model: "grok-imagine-video",
            aspectRatio: "9:16",
            width: 720,
            height: 1280,
            durationMs: 6_000,
            saved: false,
            createdAtMs: 1_765_000_200_000,
            fileName: "night-city.mp4",
            inputPath: ".goat/media/media-04.mp4",
            url: "/api/media-gen/file/media-04",
            thumbUrl: nil,
            urlsExpireAtMs: 1_799_000_000_000,
            previewImageData: nil
        ),
    ]

    static func dimensions(for aspectRatio: String) -> (width: Int, height: Int) {
        switch aspectRatio {
        case "16:9": return (1536, 864)
        case "9:16": return (864, 1536)
        case "4:5": return (1024, 1280)
        case "3:2": return (1536, 1024)
        case "4:3": return (1280, 960)
        case "3:4": return (960, 1280)
        default: return (1024, 1024)
        }
    }

    /// Generates a deterministic monochrome architectural PNG for offline preview and snapshot rendering.
    public static func makeStudioArtworkPNG(seed: Int, aspectRatio: String) -> Data? {
        #if canImport(CoreGraphics) && canImport(ImageIO) && canImport(UniformTypeIdentifiers)
        let aspect = MediaStudioLogic.aspectRatio(ratio: aspectRatio, width: nil, height: nil)
        let width = 320
        let height = max(120, min(560, Int((Double(width) / aspect).rounded())))
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        guard let ctx = CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: 0,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            return nil
        }

        let palettes: [(bg: (CGFloat, CGFloat, CGFloat), mid: (CGFloat, CGFloat, CGFloat), fg: (CGFloat, CGFloat, CGFloat))] = [
            ((0.83, 0.85, 0.88), (0.66, 0.70, 0.75), (0.28, 0.31, 0.36)),
            ((0.89, 0.87, 0.84), (0.74, 0.71, 0.67), (0.36, 0.34, 0.32)),
            ((0.20, 0.22, 0.26), (0.35, 0.38, 0.44), (0.78, 0.80, 0.84)),
            ((0.15, 0.17, 0.20), (0.28, 0.31, 0.36), (0.64, 0.68, 0.74)),
        ]
        let swatch = palettes[abs(seed) % palettes.count]
        ctx.setFillColor(red: swatch.bg.0, green: swatch.bg.1, blue: swatch.bg.2, alpha: 1)
        ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))

        ctx.setFillColor(red: swatch.mid.0, green: swatch.mid.1, blue: swatch.mid.2, alpha: 1)
        ctx.fill(CGRect(x: 0, y: 0, width: width, height: Int(Double(height) * 0.42)))

        ctx.setFillColor(red: swatch.fg.0, green: swatch.fg.1, blue: swatch.fg.2, alpha: 0.92)
        let circleDiameter = CGFloat(min(width, height)) * 0.36
        let cx = CGFloat(width) * (seed % 2 == 0 ? 0.52 : 0.44) - circleDiameter * 0.5
        let cy = CGFloat(height) * 0.48 - circleDiameter * 0.5
        ctx.fillEllipse(in: CGRect(x: cx, y: cy, width: circleDiameter, height: circleDiameter))

        guard let cgImage = ctx.makeImage() else { return nil }
        let out = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(out, UTType.png.identifier as CFString, 1, nil) else {
            return nil
        }
        CGImageDestinationAddImage(dest, cgImage, nil)
        guard CGImageDestinationFinalize(dest) else { return nil }
        return out as Data
        #else
        return nil
        #endif
    }
}
