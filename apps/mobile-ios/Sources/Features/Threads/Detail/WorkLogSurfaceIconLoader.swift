import CoreGraphics
import Foundation
import ImageIO
import SwiftUI

/// Real site and app icons for work-log rows (RN `BrowserAppIcon`, web `surfaceIconUrl.ts`). The host names an icon by the SHA-256
/// of its PNG, so one decoded image serves every machine. A failure is remembered for a short while per machine, and the
/// row keeps its glyph.
@MainActor
final class WorkLogSurfaceIconLoader {
    static let shared = WorkLogSurfaceIconLoader()
    static let maxImages = 128
    static let retryDelay: TimeInterval = 30
    private nonisolated static let maxPixelSize = 64

    private struct Request: Hashable {
        let environmentID: String
        let iconHash: String
    }

    private var images: [String: CGImage] = [:]
    private var order: [String] = []
    private var failedAt: [Request: Date] = [:]
    private var inFlight: [Request: Task<CGImage?, Never>] = [:]

    /// A lowercase 64-digit hex hash, or nil.
    nonisolated static func cleanHash(_ raw: String?) -> String? {
        guard let hash = raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), hash.utf8.count == 64,
              hash.utf8.allSatisfy({ (0x30...0x39).contains($0) || (0x61...0x66).contains($0) }) else { return nil }
        return hash
    }

    func cachedImage(_ iconHash: String?) -> CGImage? {
        Self.cleanHash(iconHash).flatMap { images[$0] }
    }

    func image(
        iconHash: String?, environmentID: String, now: Date = Date(), fetch: @escaping @Sendable (_ iconHash: String) async throws -> Data
    ) async -> CGImage? {
        guard let hash = Self.cleanHash(iconHash) else { return nil }
        if let cached = images[hash] { return cached }
        let request = Request(environmentID: environmentID, iconHash: hash)
        if let failed = failedAt[request], now.timeIntervalSince(failed) < Self.retryDelay { return nil }
        if let running = inFlight[request] { return await running.value }
        let task = Task.detached(priority: .utility) { () -> CGImage? in
            guard let data = try? await fetch(hash) else { return nil }
            return Self.decode(data)
        }
        inFlight[request] = task
        let image = await task.value
        inFlight.removeValue(forKey: request)
        if let image {
            failedAt.removeValue(forKey: request)
            store(image, for: hash)
        } else {
            failedAt = failedAt.filter { now.timeIntervalSince($0.value) < Self.retryDelay }
            failedAt[request] = now
        }
        return image
    }

    private func store(_ image: CGImage, for hash: String) {
        if images.updateValue(image, forKey: hash) == nil { order.append(hash) }
        while order.count > Self.maxImages { images.removeValue(forKey: order.removeFirst()) }
    }

    private nonisolated static func decode(_ data: Data) -> CGImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        return CGImageSourceCreateThumbnailAtIndex(source, 0, [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceThumbnailMaxPixelSize: maxPixelSize,
        ] as CFDictionary)
    }
}

extension ThreadFeedActivity {
    /// The glyph of the surface a screen step works on (RN `SurfaceUseIcon`), else the row's own glyph.
    var surfaceGlyph: ThreadWorkLogGlyph {
        switch screenCell?.targetKind {
        case .site, .browser: .symbol("globe")
        case .app, .desktop: .symbol("desktopcomputer")
        case .phone: .symbol("iphone")
        case nil: rowGlyph
        }
    }
}

/// A work-log row's icon slot: the target's real icon once loaded, the glyph until then and whenever there is none.
struct WorkLogSurfaceIconView: View {
    @Environment(\.threadMcpAppContext) private var feedContext
    @Environment(\.goatActiveThreadRef) private var threadRef
    let iconHash: String?
    let glyph: ThreadWorkLogGlyph
    let color: Color
    var loader = WorkLogSurfaceIconLoader.shared
    @State private var loadedHash: String?

    var body: some View {
        // Read here so the slot redraws once the shared loader holds the image.
        let _ = loadedHash
        Group {
            if let image = loader.cachedImage(iconHash) {
                Image(decorative: image, scale: 1)
                    .resizable()
                    .scaledToFit()
                    .frame(width: 16, height: 16)
                    .clipShape(RoundedRectangle(cornerRadius: 3, style: .continuous))
            } else {
                ThreadWorkLogGlyphView(glyph, color: color)
            }
        }
        .frame(width: ThreadWorkLogMetrics.iconSlot, height: ThreadWorkLogMetrics.iconSlot)
        .accessibilityHidden(true)
        .task(id: iconHash) {
            guard let iconHash, loader.cachedImage(iconHash) == nil,
                  let client = feedContext?.viewModel.client as? any GoatGroupsAttentionAndExtendedRpcsProtocol else { return }
            let environmentID = threadRef?.environmentId ?? feedContext?.environmentID ?? ""
            let image = await loader.image(iconHash: iconHash, environmentID: environmentID) { hash in
                try await client.loadSurfaceIcon(environmentID: environmentID, iconHash: hash)
            }
            if image != nil, !Task.isCancelled { loadedHash = iconHash }
        }
    }
}
