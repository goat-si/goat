import AVFoundation
import AVKit
import CoreGraphics
import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Pure RN-exact sizing & aspect-ratio rules matching `apps/mobile/src/components/MediaVideoPlayer.tsx:213-228`.
public enum ThreadMarkdownVideoLayout {
    public static let minAspectRatio: CGFloat = 9.0 / 16.0
    public static let maxAspectRatio: CGFloat = 16.0 / 9.0
    public static let defaultAspectRatio: CGFloat = 16.0 / 9.0
    public static let maxInlineWidth: CGFloat = 480
    public static let maxInlineHeight: CGFloat = 360
    public static let cornerRadius: CGFloat = 10

    public static func clampAspectRatio(_ ratio: CGFloat?) -> CGFloat {
        guard let ratio, ratio.isFinite, ratio > 0 else {
            return defaultAspectRatio
        }
        return min(maxAspectRatio, max(minAspectRatio, ratio))
    }

    public static func resolveInlineMaxWidth(aspectRatio: CGFloat) -> CGFloat {
        let clamped = clampAspectRatio(aspectRatio)
        return min(maxInlineWidth, (maxInlineHeight * clamped).rounded())
    }

    public static func displayTitle(title: String, sourcePath: String) -> String {
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty { return trimmed }
        let stripped = sourcePath
            .split(whereSeparator: { $0 == "?" || $0 == "#" })
            .first
            .map(String.init) ?? sourcePath
        let leaf = (stripped as NSString).lastPathComponent
        let decoded = leaf.removingPercentEncoding ?? leaf
        return decoded.isEmpty ? GoatL10n.sourceText("Video") : decoded
    }
}

/// Detects standalone inline video links/embeds in Markdown paragraphs so `[Demo](clip.mp4)` and
/// bare `https://example.com/clip.mp4` render as inline `ThreadMarkdownVideoView` cards (RN `markdownMedia.ts`).
enum ThreadMarkdownStandaloneVideoParser {
    private static let allVideoExtensions: Set<String> = [
        "avi", "m4v", "mkv", "mov", "mp4", "ogv", "webm", "3gp", "3g2",
    ]

    static func isVideoExtensionPath(_ rawSource: String) -> Bool {
        let stripped = rawSource
            .split(whereSeparator: { $0 == "?" || $0 == "#" })
            .first
            .map(String.init) ?? rawSource
        let ext = (stripped as NSString).pathExtension.lowercased()
        return allVideoExtensions.contains(ext)
    }

    /// Parses a paragraph consisting solely of a single playable video link (`[label](clip.mp4)`)
    /// or bare/angle-bracketed video URL (`https://.../clip.mp4` / `<https://.../clip.mp4>`).
    /// Links carrying a `#L<n>` line anchor stay file links, matching RN `markdownMedia.ts:57`.
    static func video(in paragraph: String) -> ThreadMarkdownImage? {
        let trimmed = paragraph.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !trimmed.contains("\n") else { return nil }

        // 1. Standalone Markdown link: `[label](destination)` (not an image `![...]`, already handled by imagesOnly).
        if trimmed.hasPrefix("["), trimmed.hasSuffix(")"),
           let mid = trimmed.range(of: "]("),
           !trimmed.hasPrefix("![")
        {
            let label = String(trimmed[trimmed.index(after: trimmed.startIndex)..<mid.lowerBound])
            let destination = String(trimmed[mid.upperBound..<trimmed.index(before: trimmed.endIndex)])
                .trimmingCharacters(in: .whitespacesAndNewlines)
            guard !label.contains("["), !label.contains("]"),
                  !destination.isEmpty,
                  !destination.contains("("), !destination.contains(")"),
                  destination.rangeOfCharacter(from: .whitespacesAndNewlines) == nil
            else { return nil }
            guard isPlayableVideoDestination(destination) else { return nil }
            return ThreadMarkdownImage(alt: label, source: destination)
        }

        // 2. Bare or angle-bracketed URL: `https://.../clip.mp4` or `<https://.../clip.mp4>`.
        let bare: String
        if trimmed.hasPrefix("<"), trimmed.hasSuffix(">"), trimmed.count > 2 {
            bare = String(trimmed.dropFirst().dropLast()).trimmingCharacters(in: .whitespacesAndNewlines)
        } else {
            bare = trimmed
        }
        guard bare.rangeOfCharacter(from: .whitespacesAndNewlines) == nil,
              let url = URL(string: bare),
              let scheme = url.scheme?.lowercased(),
              (scheme == "https" || scheme == "http"),
              url.host != nil,
              !ThreadFeedLinkTarget.isLoopback(url),
              ThreadMediaKind.web(path: url.path) == .video,
              ThreadMediaKind.hasNativeWebPreview(path: url.path)
        else { return nil }

        let label = ThreadMarkdownVideoLayout.displayTitle(title: "", sourcePath: url.path)
        return ThreadMarkdownImage(alt: label, source: bare)
    }

    private static func isPlayableVideoDestination(_ destination: String) -> Bool {
        if let url = URL(string: destination),
           let scheme = url.scheme?.lowercased(),
           (scheme == "https" || scheme == "http"),
           url.host != nil
        {
            guard !ThreadFeedLinkTarget.isLoopback(url) else { return false }
            return ThreadMediaKind.web(path: url.path) == .video
                && ThreadMediaKind.hasNativeWebPreview(path: url.path)
        }
        guard case .file(let path, let line) = ThreadFeedLink.classify(destination), line == nil else {
            return false
        }
        return ThreadMediaKind(path: path) == .video && ThreadMediaKind.hasNativePreview(path: path)
    }
}

/// Bounded `@MainActor` LRU cache for first-frame video posters & natural aspect ratios.
/// Generates thumbnails off the main actor via `AVAssetImageGenerator` with orientation transform.
@MainActor
final class ThreadVideoPosterCache {
    struct Entry: Sendable {
        let image: CGImage?
        let aspectRatio: CGFloat
    }

    static let shared = ThreadVideoPosterCache(capacity: 48)

    private let capacity: Int
    private var storage: [String: (entry: Entry, stamp: UInt64)] = [:]
    private var inFlight: [String: (token: UUID, task: Task<Entry?, Never>)] = [:]
    private var clock: UInt64 = 0
    private nonisolated(unsafe) var observers: [any NSObjectProtocol] = []

    init(capacity: Int = 48) {
        self.capacity = max(8, capacity)
        #if canImport(UIKit)
        let mem = NotificationCenter.default.addObserver(
            forName: UIApplication.didReceiveMemoryWarningNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.trimMemory() }
        }
        observers.append(mem)
        #endif
        let trim = NotificationCenter.default.addObserver(
            forName: .goatVolatileCachesShouldTrim,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.trimMemory() }
        }
        observers.append(trim)
    }

    deinit {
        for token in observers {
            NotificationCenter.default.removeObserver(token)
        }
    }

    private static func cacheKey(for url: URL, maxPixelDimension: CGFloat) -> String {
        let clampedMax = Int(max(120, min(1440, maxPixelDimension)).rounded())
        return "\(url.absoluteString)|\(clampedMax)"
    }

    func cachedEntry(for url: URL, maxPixelDimension: CGFloat = 960) -> Entry? {
        let key = Self.cacheKey(for: url, maxPixelDimension: maxPixelDimension)
        guard let found = storage[key] else { return nil }
        clock &+= 1
        storage[key] = (found.entry, clock)
        return found.entry
    }

    func loadPoster(for url: URL, maxPixelDimension: CGFloat = 960) async -> Entry? {
        let clampedMax = max(120, min(1440, maxPixelDimension))
        let key = Self.cacheKey(for: url, maxPixelDimension: clampedMax)
        if let hit = cachedEntry(for: url, maxPixelDimension: clampedMax) {
            return hit
        }
        let token: UUID
        let task: Task<Entry?, Never>
        if let existing = inFlight[key] {
            token = existing.token
            task = existing.task
        } else {
            let newToken = UUID()
            let created = Task.detached(priority: .utility) { () -> Entry? in
                await Self.extractPoster(url: url, maxPixelDimension: clampedMax)
            }
            inFlight[key] = (newToken, created)
            token = newToken
            task = created
        }
        let result = await task.value
        if inFlight[key]?.token == token {
            inFlight[key] = nil
        }
        // Only cache entries that yielded a decoded poster image so transient network/auth failures can retry.
        if let result, result.image != nil {
            clock &+= 1
            storage[key] = (result, clock)
            if storage.count > capacity, let evicted = storage.min(by: { $0.value.stamp < $1.value.stamp })?.key {
                storage.removeValue(forKey: evicted)
            }
        }
        return result
    }

    func trimMemory() {
        storage.removeAll()
    }

    private nonisolated static func extractPoster(url: URL, maxPixelDimension: CGFloat) async -> Entry? {
        let asset = AVURLAsset(url: url)
        var resolvedRatio = ThreadMarkdownVideoLayout.defaultAspectRatio
        var foundTrackRatio = false
        if let tracks = try? await asset.loadTracks(withMediaType: .video), let track = tracks.first {
            if let (naturalSize, preferredTransform) = try? await track.load(.naturalSize, .preferredTransform) {
                let transformed = naturalSize.applying(preferredTransform)
                let width = abs(transformed.width)
                let height = abs(transformed.height)
                if width > 0, height > 0 {
                    resolvedRatio = ThreadMarkdownVideoLayout.clampAspectRatio(width / height)
                    foundTrackRatio = true
                }
            }
        }
        let generator = AVAssetImageGenerator(asset: asset)
        generator.appliesPreferredTrackTransform = true
        generator.maximumSize = CGSize(width: maxPixelDimension, height: maxPixelDimension)
        let cgImage: CGImage?
        do {
            let result = try await generator.image(at: .zero)
            cgImage = result.image
        } catch {
            cgImage = nil
        }
        if let cgImage, cgImage.width > 0, cgImage.height > 0, !foundTrackRatio {
            resolvedRatio = ThreadMarkdownVideoLayout.clampAspectRatio(CGFloat(cgImage.width) / CGFloat(cgImage.height))
        }
        guard cgImage != nil || foundTrackRatio else { return nil }
        return Entry(image: cgImage, aspectRatio: resolvedRatio)
    }
}

/// Inline Markdown video card matching RN `ThreadMarkdownVideo` / `MediaVideoPlayer`:
/// aspect-ratio poster card, tap-to-play `AVPlayer`, top-trailing fullscreen button, authenticated
/// local/remote relay asset resolution via `ThreadMediaLoader`, and retryable error fallback.
struct ThreadMarkdownVideoView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let item: ThreadMediaItem
    let image: ThreadMarkdownImage
    @ObservedObject var loader: ThreadMediaLoader
    let workspaceRoot: String?
    let openFile: (@MainActor @Sendable (String, Int?) -> Void)?
    let onOpenFullscreen: () -> Void

    @State private var poster: ThreadVideoPosterCache.Entry?
    @State private var player: AVPlayer?
    @State private var isPreparingPlayback = false
    @State private var playbackFailed = false
    @State private var statusObservation: NSKeyValueObservation?

    private var title: String {
        ThreadMarkdownVideoLayout.displayTitle(title: item.title, sourcePath: image.source)
    }

    private var aspectRatio: CGFloat {
        poster?.aspectRatio ?? ThreadMarkdownVideoLayout.defaultAspectRatio
    }

    private var resolvedURL: URL? {
        loader.url(for: item)
    }

    private var isUnavailable: Bool {
        loader.hasFailed(item) || playbackFailed
    }

    private var canRetry: Bool {
        if case .workspace = item.source { return loader.loadWorkspace != nil }
        return true
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: ThreadMarkdownVideoLayout.cornerRadius, style: .continuous)
        ZStack {
            Color.black

            if isUnavailable {
                unavailableBody
            } else if let player {
                VideoPlayer(player: player)
                    .accessibilityLabel(title)
                    .overlay {
                        if isPreparingPlayback {
                            ProgressView()
                                .tint(.white)
                                .accessibilityLabel(GoatL10n.sourceText("Loading video", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                                .allowsHitTesting(false)
                        }
                    }
                    .overlay(alignment: .topTrailing) {
                        fullscreenButton
                    }
            } else if let url = resolvedURL {
                posterCard(url: url)
            } else {
                ProgressView()
                    .tint(.white)
                    .accessibilityLabel(GoatL10n.sourceText("Loading video", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }
        }
        .frame(maxWidth: ThreadMarkdownVideoLayout.resolveInlineMaxWidth(aspectRatio: aspectRatio))
        .aspectRatio(aspectRatio, contentMode: .fit)
        .clipShape(shape)
        .overlay(
            shape.strokeBorder(palette.hairlineColor, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .contextMenu {
            ThreadMediaActions(
                item: item,
                url: loader.actionURL(for: item),
                context: ThreadMediaContext(workspaceRoot: workspaceRoot, openFile: openFile)
            )
        }
        .task(id: loader.revision(for: item)) {
            await loader.load(item)
        }
        .task(id: resolvedURL) {
            guard let url = resolvedURL else { return }
            if let cached = ThreadVideoPosterCache.shared.cachedEntry(for: url) {
                poster = cached
                return
            }
            let loaded = await ThreadVideoPosterCache.shared.loadPoster(for: url)
            guard !Task.isCancelled, let loaded else { return }
            poster = loaded
        }
        .onDisappear {
            stopPlayback()
        }
    }

    private func posterCard(url: URL) -> some View {
        Button {
            startPlayback(url: url)
        } label: {
            ZStack {
                if let cgImage = poster?.image {
                    Image(decorative: cgImage, scale: 1.0)
                        .resizable()
                        .scaledToFit()
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
                if isPreparingPlayback {
                    ProgressView()
                        .tint(.white)
                        .accessibilityLabel(GoatL10n.sourceText("Loading video", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                } else {
                    ZStack {
                        Circle()
                            .fill(Color.black.opacity(0.6))
                            .frame(width: 48, height: 48)
                        Image(systemName: "play.fill")
                            .font(.system(size: 20, weight: .semibold))
                            .foregroundStyle(.white)
                            .offset(x: 1.5)
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(isPreparingPlayback)
        .accessibilityLabel(GoatL10n.sourceText("Play \(title)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        .accessibilityHint(GoatL10n.sourceText("Touch and hold for media actions", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        .overlay(alignment: .topTrailing) {
            fullscreenButton
        }
        .overlay(alignment: .bottomTrailing) {
            Text(title)
                .font(.caption)
                .foregroundStyle(.white)
                .lineLimit(1)
                .truncationMode(.middle)
                .padding(.horizontal, 8)
                .padding(.vertical, 4)
                .background(Color.black.opacity(0.6), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                .padding(8)
                .allowsHitTesting(false)
        }
    }

    private var fullscreenButton: some View {
        Button {
            stopPlayback()
            onOpenFullscreen()
        } label: {
            Image(systemName: "arrow.up.left.and.arrow.down.right")
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: 30, height: 30)
                .background(Color.black.opacity(0.6), in: Circle())
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(GoatL10n.sourceText("Open \(title) fullscreen", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
    }

    private var unavailableBody: some View {
        VStack(spacing: 10) {
            Image(systemName: "play.slash")
                .font(.system(size: 22, weight: .medium))
                .foregroundStyle(.white.opacity(0.75))
            Text(GoatL10n.sourceText("Video unavailable", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                .font(.subheadline)
                .foregroundStyle(.white.opacity(0.85))
                .multilineTextAlignment(.center)
            if canRetry {
                Button {
                    retryLoad()
                } label: {
                    Text(
                        loader.isRetrying(item)
                            ? GoatL10n.sourceText("Retrying…", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
                            : GoatL10n.sourceText("Retry", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
                    )
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(.white)
                        .padding(.horizontal, 14)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(loader.isRetrying(item))
                .accessibilityLabel(GoatL10n.sourceText("Retry video", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }
        }
        .padding(16)
    }

    private func startPlayback(url: URL) {
        stopPlayback()
        playbackFailed = false
        isPreparingPlayback = true
        let playerItem = AVPlayerItem(url: url)
        let newPlayer = AVPlayer(playerItem: playerItem)
        let mediaItem = item
        statusObservation = playerItem.observe(\.status, options: [.initial, .new]) { observedItem, _ in
            let status = observedItem.status
            Task { @MainActor in
                guard self.player === newPlayer, newPlayer.currentItem === observedItem else { return }
                switch status {
                case .readyToPlay:
                    isPreparingPlayback = false
                    loader.markLoaded(mediaItem)
                case .failed:
                    isPreparingPlayback = false
                    playbackFailed = true
                    loader.markFailed(mediaItem)
                    stopPlayback()
                case .unknown:
                    break
                @unknown default:
                    break
                }
            }
        }
        player = newPlayer
        newPlayer.play()
    }

    private func retryLoad() {
        stopPlayback()
        playbackFailed = false
        let mediaItem = item
        Task {
            await loader.retry(mediaItem)
            guard !Task.isCancelled else { return }
            if loader.hasFailed(mediaItem) {
                return
            }
            if let freshURL = loader.url(for: mediaItem) {
                startPlayback(url: freshURL)
            } else {
                loader.markFailed(mediaItem)
            }
        }
    }

    private func stopPlayback() {
        statusObservation?.invalidate()
        statusObservation = nil
        player?.pause()
        player = nil
        isPreparingPlayback = false
    }
}

/// Clean fallback card for inline markdown video embeds that cannot be resolved (e.g. loopback URL,
/// unsupported video container, or offline workspace without media loader).
struct ThreadMarkdownVideoUnavailableCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let title: String

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: ThreadMarkdownVideoLayout.cornerRadius, style: .continuous)
        VStack(spacing: 6) {
            Image(systemName: "play.slash")
                .font(.system(size: 20, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
            Text(GoatL10n.sourceText("Video unavailable", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
            if !title.isEmpty {
                Text(title)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color.opacity(0.85))
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
        }
        .padding(14)
        .frame(maxWidth: 320, minHeight: 120)
        .background(ThreadRNFeedStyle.mdCodeBg(for: palette).color)
        .clipShape(shape)
        .overlay(
            shape.strokeBorder(palette.hairlineColor, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .accessibilityElement(children: .combine)
        .accessibilityLabel(GoatL10n.sourceText("Video unavailable, \(title)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
    }
}

/// Staged composer strip with RN-parity `72x72` thumbnails for BOTH images and videos (first-frame poster
/// + play badge + `44pt` remove target), falling back to recessed file pills for non-media documents.
struct ComposerMediaAwareAttachmentStripView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let attachments: [ComposerAttachmentItem]
    let onRemove: (String) -> Void

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 10) {
                ForEach(attachments) { item in
                    if DraftAttachmentMediaMIME.isVideo(
                        mimeType: item.mimeType,
                        fileName: item.fileName,
                        localURI: item.localURI
                    ) {
                        ComposerVideoThumbnailTile(item: item) {
                            onRemove(item.id)
                        }
                    } else if ComposerAttachmentPresentation.isImageAttachment(item) {
                        ComposerStripImageTile(item: item) {
                            onRemove(item.id)
                        }
                    } else {
                        filePill(item)
                    }
                }
            }
            .padding(.horizontal, ComposerCapsuleStyle.expandedEditorHorizontalPadding)
            .padding(.top, 10)
            .padding(.bottom, 2)
        }
    }

    private func filePill(_ item: ComposerAttachmentItem) -> some View {
        HStack(spacing: 6) {
            Image(systemName: "doc")
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(item.fileName)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .truncationMode(.middle)
                .frame(maxWidth: 160, alignment: .leading)
            Button {
                onRemove(item.id)
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel(GoatL10n.sourceText("Remove \(item.fileName)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        }
        .padding(.leading, 10)
        .padding(.trailing, 2)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .background(palette.recessedTray.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color.opacity(0.6), lineWidth: GoatTokens.Layout.hairlineWidth)
        )
    }
}

private struct ComposerStripImageTile: View {
    @Environment(\.goatPalette) private var palette
    let item: ComposerAttachmentItem
    let onRemove: () -> Void
    @State private var thumbnail: CGImage?
    @State private var loadedURI: String?

    private var tileShape: RoundedRectangle {
        RoundedRectangle(cornerRadius: ComposerAttachmentStripView.thumbnailCornerRadius, style: .continuous)
    }

    var body: some View {
        ZStack(alignment: .topTrailing) {
            Group {
                if let cgImage = thumbnail {
                    Image(decorative: cgImage, scale: 1.0)
                        .resizable()
                        .scaledToFill()
                } else {
                    Image(systemName: "photo")
                        .font(.system(size: 20, weight: .regular))
                        .foregroundStyle(palette.iconMuted.color)
                }
            }
            .frame(width: ComposerAttachmentStripView.thumbnailSize, height: ComposerAttachmentStripView.thumbnailSize)
            .background(palette.recessedTray.color)
            .clipShape(tileShape)
            .overlay(tileShape.strokeBorder(palette.border.color.opacity(0.6), lineWidth: GoatTokens.Layout.hairlineWidth))

            ComposerThumbnailRemoveButton(fileName: item.fileName, onRemove: onRemove)
        }
        .task(id: item.localURI) {
            let uri = item.localURI
            guard loadedURI != uri else { return }
            let decoded = await Task.detached(priority: .userInitiated) {
                ComposerAttachmentPresentation.decodeThumbnailCGImage(from: uri)
            }.value
            guard !Task.isCancelled else { return }
            thumbnail = decoded
            loadedURI = uri
        }
    }
}

/// `72x72` rounded-16pt video thumbnail tile matching RN `VideoAttachmentTile` / `ComposerAttachmentStrip`.
struct ComposerVideoThumbnailTile: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let item: ComposerAttachmentItem
    let onRemove: () -> Void
    @State private var posterImage: CGImage?
    @State private var loadedURI: String?

    private var tileShape: RoundedRectangle {
        RoundedRectangle(cornerRadius: ComposerAttachmentStripView.thumbnailCornerRadius, style: .continuous)
    }

    var body: some View {
        ZStack(alignment: .topTrailing) {
            ZStack {
                Color.black
                if let posterImage {
                    Image(decorative: posterImage, scale: 1.0)
                        .resizable()
                        .scaledToFill()
                } else {
                    Image(systemName: "film")
                        .font(.system(size: 20, weight: .regular))
                        .foregroundStyle(.white.opacity(0.75))
                }
                Circle()
                    .fill(Color.black.opacity(0.6))
                    .frame(width: 26, height: 26)
                Image(systemName: "play.fill")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.white)
                    .offset(x: 1)
            }
            .frame(width: ComposerAttachmentStripView.thumbnailSize, height: ComposerAttachmentStripView.thumbnailSize)
            .clipShape(tileShape)
            .overlay(tileShape.strokeBorder(palette.border.color.opacity(0.6), lineWidth: GoatTokens.Layout.hairlineWidth))
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(GoatL10n.sourceText("Video \(item.fileName)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))

            ComposerThumbnailRemoveButton(fileName: item.fileName, onRemove: onRemove)
        }
        .task(id: item.localURI) {
            let uri = item.localURI
            guard loadedURI != uri else { return }
            let url = ComposerAttachmentPresentation.resolveLocalFileURL(from: uri)
            guard url.isFileURL, FileManager.default.fileExists(atPath: url.path) else { return }
            let entry = await ThreadVideoPosterCache.shared.loadPoster(for: url, maxPixelDimension: 240)
            guard !Task.isCancelled else { return }
            posterImage = entry?.image
            loadedURI = uri
        }
    }
}

private struct ComposerThumbnailRemoveButton: View {
    @Environment(\.locale) private var locale
    let fileName: String
    let onRemove: () -> Void

    var body: some View {
        Button(action: onRemove) {
            ZStack(alignment: .topTrailing) {
                Color.clear
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                Image(systemName: "xmark")
                    .font(.system(size: 9, weight: .bold))
                    .foregroundStyle(Color.white)
                    .frame(
                        width: ComposerAttachmentStripView.removeBadgeSize,
                        height: ComposerAttachmentStripView.removeBadgeSize
                    )
                    .background(Color.black.opacity(0.62), in: Circle())
                    .padding(4)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(GoatL10n.sourceText("Remove \(fileName)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
    }
}
