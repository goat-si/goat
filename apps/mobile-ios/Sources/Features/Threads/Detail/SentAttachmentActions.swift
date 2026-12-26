import AVFoundation
import AVKit
import CoreGraphics
import SwiftUI

/// Classifies sent attachments consistently with RN (`video/*` MIME or `.mp4`/`.mov`/`.webm`/`.m4v` extension).
enum SentAttachmentMediaClassifier {
    @MainActor
    static func isVideo(_ item: ThreadMessageAttachment) -> Bool {
        if SentMediaPresentation.kind(item) == .video { return true }
        guard item.kind == .file else { return false }
        return DraftAttachmentMediaMIME.isVideo(mimeType: item.mimeType, fileName: item.name)
    }

    @MainActor
    static func isAudio(_ item: ThreadMessageAttachment) -> Bool {
        SentMediaPresentation.kind(item) == .audio
    }
}

/// A private directory per operation avoids filename collisions between hosts.
/// Keep the file until the player or system share sheet releases it.
final class SentAttachmentFile: Identifiable, Sendable {
    let url: URL
    private let folder: URL

    init(data: Data, name: String) throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        let leaf = (name as NSString).lastPathComponent
        guard !leaf.isEmpty, leaf != ".", leaf != "..", !leaf.contains("/"), !leaf.contains("\\"),
              leaf.rangeOfCharacter(from: .controlCharacters) == nil else { throw CocoaError(.fileWriteInvalidFileName) }
        folder = directory
        url = directory.appendingPathComponent(leaf)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        do { try data.write(to: url, options: [.atomic]) }
        catch {
            try? FileManager.default.removeItem(at: directory)
            throw error
        }
    }

    deinit { try? FileManager.default.removeItem(at: folder) }
}

struct SentAttachmentActions<Label: View>: View {
    @Environment(\.locale) private var locale
    let thread: GoatThreadRef
    let item: ThreadMessageAttachment
    let loader: any SentAttachmentLoading
    let open: () -> Void
    @ViewBuilder let label: () -> Label
    @State private var operation: Operation?
    @State private var player: AVPlayer?
    @State private var playingFile: SentAttachmentFile?
    @State private var poster: ThreadVideoPosterCache.Entry?
    @State private var isFullscreenPresented = false
    @State private var isRowVisible = true
    @State private var shareFile: SentAttachmentFile?
    @State private var failed = false
    @StateObject private var viewerLoader = ThreadMediaLoader(loadWorkspace: nil)
    private enum Operation { case play, fullscreen, share }

    private var isVideo: Bool { SentAttachmentMediaClassifier.isVideo(item) }
    private var isAudio: Bool { SentAttachmentMediaClassifier.isAudio(item) }
    private var aspectRatio: CGFloat {
        poster?.aspectRatio ?? ThreadMarkdownVideoLayout.defaultAspectRatio
    }

    var body: some View {
        let playable = isAudio || isVideo
        Group {
            if let player {
                if isVideo {
                    let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
                    VideoPlayer(player: player)
                        .frame(maxWidth: min(300, ThreadMarkdownVideoLayout.resolveInlineMaxWidth(aspectRatio: aspectRatio)))
                        .aspectRatio(aspectRatio, contentMode: .fit)
                        .clipShape(shape)
                        .overlay(alignment: .topTrailing) {
                            fullscreenExpandButton
                        }
                        .accessibilityLabel(item.name)
                } else {
                    VideoPlayer(player: player)
                        .frame(maxWidth: 300)
                        .frame(height: 72)
                        .accessibilityLabel(item.name)
                }
            } else if isVideo {
                SentVideoPosterCard(
                    name: item.name,
                    sizeLabel: ThreadMessageAttachmentsView.formatSize(item.sizeBytes),
                    poster: poster,
                    isLoading: operation == .play || operation == .fullscreen,
                    onPlay: { operation = .play },
                    onFullscreen: {
                        if playingFile != nil {
                            isFullscreenPresented = true
                        } else {
                            operation = .fullscreen
                        }
                    }
                )
            } else {
                Button {
                    if playable { operation = .play } else { open() }
                } label: {
                    if isAudio {
                        LabelView(name: item.name, video: false)
                    } else {
                        label()
                    }
                }
                .buttonStyle(.plain)
                .accessibilityLabel(playable ? GoatL10n.sourceText("Play \(item.name)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : GoatL10n.sourceText("Open \(item.name)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }
        }
        .overlay {
            if operation != nil && !isVideo {
                ProgressView(GoatL10n.sourceText("Opening attachment", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }
        }
        .contextMenu {
            if isVideo {
                Button(GoatL10n.sourceText("Open fullscreen", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), systemImage: "arrow.up.left.and.arrow.down.right") {
                    if playingFile != nil {
                        player?.pause()
                        isFullscreenPresented = true
                    } else {
                        operation = .fullscreen
                    }
                }
            }
            Button(GoatL10n.sourceText("Share", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), systemImage: "square.and.arrow.up") { operation = .share }
        }
        .disabled(operation != nil)
        .task(id: operation) {
            guard let operation else { return }
            defer { if !Task.isCancelled { self.operation = nil } }
            do {
                let file: SentAttachmentFile
                if let existing = playingFile, operation != .share {
                    file = existing
                } else {
                    let data = try await loader.loadSentAttachment(thread: thread, attachment: item)
                    try Task.checkCancellation()
                    let name = item.name
                    file = try await Task.detached(priority: .userInitiated) {
                        try SentAttachmentFile(data: data, name: name)
                    }.value
                }
                try Task.checkCancellation()
                switch operation {
                case .share:
                    shareFile = file
                case .fullscreen:
                    let asset = AVURLAsset(url: file.url)
                    guard try await asset.load(.isPlayable) else { throw CocoaError(.fileReadCorruptFile) }
                    try Task.checkCancellation()
                    playingFile = file
                    if poster == nil {
                        poster = await ThreadVideoPosterCache.shared.loadPoster(for: file.url, maxPixelDimension: 640)
                    }
                    player?.pause()
                    isFullscreenPresented = true
                case .play:
                    let asset = AVURLAsset(url: file.url)
                    guard try await asset.load(.isPlayable) else { throw CocoaError(.fileReadCorruptFile) }
                    try Task.checkCancellation()
                    playingFile = file
                    if isVideo, poster == nil {
                        poster = await ThreadVideoPosterCache.shared.loadPoster(for: file.url, maxPixelDimension: 640)
                    }
                    let newPlayer = AVPlayer(playerItem: AVPlayerItem(asset: asset))
                    self.player = newPlayer
                    newPlayer.play()
                }
            } catch {
                if !Task.isCancelled, !(error is CancellationError), (error as? URLError)?.code != .cancelled { failed = true }
            }
        }
        .onAppear {
            isRowVisible = true
        }
        .onDisappear {
            isRowVisible = false
            operation = nil
            player?.pause()
            player = nil
            if !isFullscreenPresented {
                playingFile = nil
            }
        }
        .onChange(of: isFullscreenPresented) { _, presented in
            if !presented && !isRowVisible {
                playingFile = nil
            }
        }
        .threadMediaViewer(
            isPresented: $isFullscreenPresented,
            items: playingFile.map { [ThreadMediaItem(id: 0, title: item.name, source: .localExport($0.url), kind: .video)] } ?? [],
            index: 0,
            loader: viewerLoader
        )
        .alert(GoatL10n.sourceText("Could not open attachment", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), isPresented: $failed) {
            Button(GoatL10n.sourceText("OK", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), role: .cancel) {}
        } message: { Text(GoatL10n.sourceText("The attachment could not be opened.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) }
        .sheet(item: $shareFile) { file in
            #if canImport(UIKit)
            SentShareSheet(file: file)
            #else
            ShareLink(item: file.url).padding()
            #endif
        }
    }

    private var fullscreenExpandButton: some View {
        Button {
            player?.pause()
            isFullscreenPresented = true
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
        .accessibilityLabel(GoatL10n.sourceText("Open \(item.name) fullscreen", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
    }

    private struct SentVideoPosterCard: View {
        @Environment(\.locale) private var locale
        @Environment(\.goatPalette) private var palette
        let name: String
        let sizeLabel: String
        let poster: ThreadVideoPosterCache.Entry?
        let isLoading: Bool
        let onPlay: () -> Void
        let onFullscreen: () -> Void

        private var aspectRatio: CGFloat {
            poster?.aspectRatio ?? ThreadMarkdownVideoLayout.defaultAspectRatio
        }

        var body: some View {
            let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
            ZStack {
                Button(action: onPlay) {
                    ZStack {
                        Color.black
                        if let cgImage = poster?.image {
                            Image(decorative: cgImage, scale: 1.0)
                                .resizable()
                                .scaledToFill()
                        }
                        if isLoading {
                            ProgressView()
                                .tint(.white)
                                .accessibilityLabel(GoatL10n.sourceText("Opening video", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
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
                .accessibilityLabel(GoatL10n.sourceText("Play \(name)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }
            .frame(maxWidth: min(300, ThreadMarkdownVideoLayout.resolveInlineMaxWidth(aspectRatio: aspectRatio)))
            .aspectRatio(aspectRatio, contentMode: .fit)
            .overlay(alignment: .topTrailing) {
                Button(action: onFullscreen) {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(.white)
                        .frame(width: 30, height: 30)
                        .background(Color.black.opacity(0.6), in: Circle())
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Open \(name) fullscreen", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }
            .overlay(alignment: .bottomTrailing) {
                HStack(spacing: 4) {
                    Text(name)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Text("· \(sizeLabel)")
                        .goatTabularDigits()
                }
                .font(.caption)
                .foregroundStyle(.white)
                .padding(.horizontal, 8)
                .padding(.vertical, 4)
                .background(Color.black.opacity(0.6), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                .padding(8)
                .allowsHitTesting(false)
            }
            .clipShape(shape)
            .overlay(shape.strokeBorder(palette.hairlineColor, lineWidth: GoatTokens.Layout.hairlineWidth))
        }
    }

    private struct LabelView: View {
        let name: String
        let video: Bool
        @Environment(\.goatPalette) private var palette

        var body: some View {
            HStack {
                Image(systemName: video ? "play.rectangle" : "waveform")
                Text(name).font(.subheadline).lineLimit(2)
                Spacer(minLength: 0)
                Image(systemName: "play.circle")
            }
            .padding(12)
            .frame(maxWidth: 280, minHeight: 48)
            .background(palette.card.color, in: RoundedRectangle(cornerRadius: 12))
        }
    }
}

#if canImport(UIKit)
private struct SentShareSheet: UIViewControllerRepresentable {
    let file: SentAttachmentFile
    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: [file.url], applicationActivities: nil)
    }
    func updateUIViewController(_ controller: UIActivityViewController, context: Context) {}
}
#endif
