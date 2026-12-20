import AVKit
import SwiftUI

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
    let thread: GoatThreadRef
    let item: ThreadMessageAttachment
    let loader: any SentAttachmentLoading
    let open: () -> Void
    @ViewBuilder let label: () -> Label
    @State private var operation: Operation?
    @State private var player: AVPlayer?
    @State private var playingFile: SentAttachmentFile?
    @State private var shareFile: SentAttachmentFile?
    @State private var failed = false
    private enum Operation { case play, share }

    var body: some View {
        let kind = SentMediaPresentation.kind(item)
        let playable = kind == .audio || kind == .video
        Group {
            if let player {
                VideoPlayer(player: player)
                    .frame(maxWidth: 300)
                    .frame(height: kind == .audio ? 72 : 180)
                    .accessibilityLabel(item.name)
            } else {
                Button {
                    if playable { operation = .play } else { open() }
                } label: {
                    if playable {
                        LabelView(name: item.name, video: kind == .video)
                    } else {
                        label()
                    }
                }
                .buttonStyle(.plain)
                .accessibilityLabel((playable ? "Play " : "Open ") + item.name)
            }
        }
        .overlay { if operation != nil { ProgressView("Opening attachment") } }
        .contextMenu {
            Button("Share", systemImage: "square.and.arrow.up") { operation = .share }
        }
        .disabled(operation != nil)
        .task(id: operation) {
            guard let operation else { return }
            defer { if !Task.isCancelled { self.operation = nil } }
            do {
                let data = try await loader.loadSentAttachment(thread: thread, attachment: item)
                try Task.checkCancellation()
                let name = item.name
                let file = try await Task.detached(priority: .userInitiated) {
                    try SentAttachmentFile(data: data, name: name)
                }.value
                try Task.checkCancellation()
                switch operation {
                case .share: shareFile = file
                case .play:
                    let asset = AVURLAsset(url: file.url)
                    guard try await asset.load(.isPlayable) else { throw CocoaError(.fileReadCorruptFile) }
                    try Task.checkCancellation()
                    playingFile = file
                    let player = AVPlayer(playerItem: AVPlayerItem(asset: asset))
                    self.player = player
                    player.play()
                }
            } catch {
                if !Task.isCancelled, !(error is CancellationError), (error as? URLError)?.code != .cancelled { failed = true }
            }
        }
        .onDisappear {
            operation = nil
            player?.pause()
            player = nil
            playingFile = nil
        }
        .alert("Could not open attachment", isPresented: $failed) {
            Button("OK", role: .cancel) {}
        } message: { Text("The attachment could not be opened.") }
        .sheet(item: $shareFile) { file in
            #if canImport(UIKit)
            SentShareSheet(file: file)
            #else
            ShareLink(item: file.url).padding()
            #endif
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
