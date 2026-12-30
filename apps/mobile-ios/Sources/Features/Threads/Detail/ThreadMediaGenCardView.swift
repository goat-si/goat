import AVFoundation
import SwiftUI

public enum ThreadMediaGenStatus: String, Sendable, Equatable, Hashable {
    case running, completed, failed, interrupted
}

/// A generated image or video as its card shows it (RN `MediaGenCardData`, `packages/goat2-client/src/mediaGen.ts:73-97`).
public struct ThreadMediaGenCardModel: Sendable, Equatable, Hashable {
    /// Where the card gets its picture.
    enum Preview: Equatable {
        case attachment(id: String, mimeType: String)
        case workspace(path: String)
        /// The host kept the image in the tool output and named no file.
        case toolOutput
        case none
    }

    public let itemID: String
    public let kind: MediaKind
    public let operation: MediaOperation
    public let status: ThreadMediaGenStatus
    public let provider: String?
    public let model: String?
    public let attachmentID: String?
    public let savedPath: String?
    public let mimeType: String
    public let width: Int?
    public let height: Int?
    public let durationMs: Int?
    public let prompt: String?
    public let aspectRatio: String?
    public let referenceCount: Int
    public let keyframeCount: Int
    public let hasAudio: Bool
    public let transparentBackground: Bool
    public let errorMessage: String?

    var preview: Preview {
        guard status == .completed else { return .none }
        if let attachmentID { return .attachment(id: attachmentID, mimeType: mimeType) }
        if kind == .image { return .toolOutput }
        return savedPath.map { .workspace(path: $0) } ?? .none
    }

    /// The finished video as a file the player accepts: its name must end in a video type, which a saved path may not.
    var playableVideo: ThreadMessageAttachment? {
        guard status == .completed, kind == .video, let attachmentID else { return nil }
        let mime = mimeType.lowercased().hasPrefix("video/") ? mimeType.lowercased() : "video/mp4"
        let leaf = savedPath.map { ($0 as NSString).lastPathComponent } ?? "video"
        let known = ["mp4", "mov", "m4v", "webm"].contains((leaf as NSString).pathExtension.lowercased())
        let suffix = mime == "video/quicktime" ? "mov" : (mime == "video/webm" ? "webm" : "mp4")
        return ThreadMessageAttachment(id: attachmentID, kind: .file, name: known ? leaf : "\(leaf).\(suffix)", mimeType: mime, sizeBytes: 0)
    }

    var heading: String {
        switch status {
        case .failed: return ThreadLiveFeedL10n.generationFailed
        case .interrupted: return ThreadLiveFeedL10n.generationInterrupted
        case .running:
            if kind == .video { return ThreadLiveFeedL10n.generatingVideo }
            return operation == .editImage ? ThreadLiveFeedL10n.editingImage : ThreadLiveFeedL10n.generatingImage
        case .completed:
            if kind == .video { return ThreadLiveFeedL10n.generatedVideo }
            return operation == .editImage ? ThreadLiveFeedL10n.editedImage : ThreadLiveFeedL10n.generatedImage
        }
    }

    /// The facts under the picture, in RN's order (`MobileMediaGenCard.tsx:283-331`).
    var chips: [String] {
        var chips: [String] = []
        if kind == .video { chips.append(ThreadLiveFeedL10n.video) }
        if let width, let height, width > 0, height > 0 { chips.append("\(width)x\(height)") }
        if let durationMs, durationMs > 0 {
            let seconds = Int((Double(durationMs) / 1000).rounded())
            chips.append(seconds < 60 ? GoatL10n.sourceText("\(seconds)s") : "\(seconds / 60):\(String(format: "%02d", seconds % 60))")
        }
        if let aspectRatio { chips.append(aspectRatio) }
        if referenceCount > 0 { chips.append(ThreadLiveFeedL10n.references(referenceCount)) }
        if keyframeCount > 0 { chips.append(ThreadLiveFeedL10n.keyframes(keyframeCount)) }
        if hasAudio { chips.append(ThreadLiveFeedL10n.audio) }
        if transparentBackground { chips.append(ThreadLiveFeedL10n.alpha) }
        return chips.uniqued()
    }

    /// Width over height, for the frame shown while the media is made.
    var aspect: CGFloat {
        let parts = (aspectRatio ?? "").split(separator: ":").compactMap { Double($0) }
        guard parts.count == 2, parts[0] > 0, parts[1] > 0 else { return 16.0 / 9.0 }
        return CGFloat(min(2, max(0.75, parts[0] / parts[1])))
    }
}

// MARK: - Wire Parsing

extension ThreadMediaGenCardModel {
    private static let imageTools: Set<String> = [
        "media.generate_image", "media.edit_image", "generate_image", "edit_image", "generate_image_tool_call",
        "image_gen", "image_gen.imagegen", "image_edit", "generateimage", "image_generator", "image-generator",
        "media_generate_image", "media_edit_image", "media.generate.image", "media.edit.image",
    ]
    private static let videoTools: Set<String> = [
        "media.generate_video", "generate_video", "generate_video_tool_call", "image_to_video", "reference_to_video",
        "generatevideo", "generatevideotoolcall", "video_gen", "video_edit", "video_extend", "media_generate_video",
        "media.generate.video",
    ]
    private static let mediaExtensions: Set<String> = ["png", "jpg", "jpeg", "webp", "gif", "heic", "mp4", "mov", "webm", "m4v"]

    private static func normalizedTool(_ name: String) -> String {
        let lower = name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let prefix = "mcp__goat__"
        return lower.hasPrefix(prefix) ? lower.dropFirst(prefix.count).replacingOccurrences(of: "_", with: ".") : lower
    }

    static func isMediaTool(_ name: String) -> Bool {
        let tool = normalizedTool(name)
        return imageTools.contains(tool) || videoTools.contains(tool)
            || [".generate_image", ".edit_image", ".generate_video"].contains { tool.hasSuffix($0) }
    }

    /// Nil when the item is not a media generation (RN `extractMediaGenCardData`, `mediaGen.ts:265-353`). The host's compact
    /// `outputMeta.mediaGen` wins over what the tool's own output and input say.
    init?(item: [String: Any], itemID: String, toolName: String) {
        let output = item["output"] as? [String: Any]
        let input = (item["input"] as? [String: Any]) ?? (item["arguments"] as? [String: Any])
        let meta = ((item["outputMeta"] as? [String: Any])?["mediaGen"] as? [String: Any]) ?? (output?["mediaGen"] as? [String: Any])
        guard meta != nil || Self.isMediaTool(toolName) else { return nil }

        func string(_ sources: [[String: Any]?], _ keys: String...) -> String? {
            for source in sources {
                for key in keys { if let value = (source?[key] as? String)?.feedTrimmedNonEmpty { return value } }
            }
            return nil
        }
        func number(_ sources: [[String: Any]?], _ keys: String...) -> Double? {
            for source in sources {
                for key in keys {
                    if let value = (source?[key] as? NSNumber)?.doubleValue, value.isFinite, value >= 0, value < 1e9 { return value }
                }
            }
            return nil
        }
        func flag(_ keys: String...) -> Bool {
            for source in [output, input] {
                for key in keys { if let value = source?[key] as? Bool { return value } }
            }
            return false
        }
        func count(_ keys: String...) -> Int {
            for key in keys { if let list = input?[key] as? [Any] { return list.count } }
            return 0
        }

        let tool = Self.normalizedTool(toolName)
        let isVideoTool = Self.videoTools.contains(tool) || tool.contains("video")
        self.itemID = itemID
        kind = (meta?["kind"] as? String).flatMap(MediaKind.init(rawValue:)) ?? (isVideoTool ? .video : .image)
        operation = (meta?["operation"] as? String).flatMap(MediaOperation.init(rawValue:))
            ?? (kind == .video ? .generateVideo : (tool.contains("edit") ? .editImage : .generateImage))
        switch ((meta?["status"] as? String) ?? (item["status"] as? String) ?? "").lowercased() {
        case "failed", "error": status = .failed
        case "interrupted", "cancelled", "canceled": status = .interrupted
        case "running", "in_progress", "pending", "queued", "waiting": status = .running
        default: status = .completed
        }
        provider = string([meta, output, input], "provider")
        model = string([meta, output, input], "model")
        attachmentID = string([meta, output], "attachmentId", "attachment_id")
        let summary = (item["toolSummary"] as? String)?.feedTrimmedNonEmpty.flatMap { text in
            Self.mediaExtensions.contains((text as NSString).pathExtension.lowercased()) && !text.contains("\n") ? text : nil
        }
        savedPath = string([meta, output], "savedPath", "saved_path", "filePath", "file_path", "outputPath", "output_path")
            ?? string([input], "outputPath", "output_path", "filePath", "file_path") ?? summary
        mimeType = string([meta, output], "mimeType", "mime_type") ?? (kind == .video ? "video/mp4" : "image/png")
        width = number([meta, output], "width").map { Int($0) }
        height = number([meta, output], "height").map { Int($0) }
        durationMs = (number([meta, output], "durationMs", "duration_ms")
            ?? (kind == .video ? number([input], "durationSeconds", "duration_seconds", "duration").map { $0 * 1000 } : nil)).map { Int($0) }
        prompt = string([meta, output], "prompt") ?? string([input], "prompt", "description")
        aspectRatio = string([meta, output, input], "aspectRatio", "aspect_ratio")
        referenceCount = number([meta, output], "referenceCount", "reference_count").map { Int($0) }
            ?? count("referenceImages", "reference_images", "referenceImagePaths", "reference_image_paths")
        keyframeCount = number([meta, output], "keyframeCount", "keyframe_count").map { Int($0) } ?? count("keyframes")
        hasAudio = kind == .video && flag("hasAudio", "has_audio", "audio")
        transparentBackground = flag("transparentBackground", "transparent_background")
        errorMessage = status == .failed
            ? string([output], "error", "message", "reason") ?? (item["output"] as? String)?.feedTrimmedNonEmpty.map { String($0.prefix(240)) }
            : nil
    }
}

// MARK: - Media Studio

/// Opens Media Studio on a card's settings (RN `openFromCard`, `MobileMediaGenCard.tsx:172-197`).
@MainActor
enum ThreadMediaGenStudio {
    enum Intent { case reuse, edit }

    /// Edit starts from the library item when the host still has it. Without one only the prompt and settings carry over.
    nonisolated static func draft(
        _ draft: MediaStudioDraft, from media: ThreadMediaGenCardModel, intent: Intent, source: MediaLibraryItem?
    ) -> MediaStudioDraft {
        var next = draft
        next.references = []
        next.maskPath = nil
        let editSource = intent == .edit && media.kind == .image ? source : nil
        if let editSource {
            // The model that made the picture may not edit; the studio picks one that can.
            next = MediaStudioLogic.draftFromItem(draft: next, item: editSource, intent: .edit)
        } else {
            next.mode = media.kind == .video ? .video : .image
            if let model = media.model {
                next.provider = nil
                next.modelId = model
            }
        }
        if let prompt = media.prompt { next.prompt = prompt }
        if let ratio = media.aspectRatio { next.aspectRatio = ratio }
        return next
    }

    static func open(
        _ media: ThreadMediaGenCardModel, intent: Intent, client: any GoatCoreClientProtocol, thread: GoatThreadRef, navigator: GoatNavigator
    ) async {
        var source: MediaLibraryItem?
        if intent == .edit, media.kind == .image, let attachmentID = media.attachmentID, let live = try? await mobileLiveClient(client) {
            source = try? await live.mediaLibraryItem(attachmentID: attachmentID, thread: thread)
        }
        guard !Task.isCancelled else { return }
        MediaStudioSessionCache.shared.updateDraft(for: thread.environmentId, client: GoatCoreMediaStudioClient(core: client)) {
            draft($0, from: media, intent: intent, source: source)
        }
        _ = navigator.navigate(.mediaStudio(environmentId: thread.environmentId))
    }
}

extension LiveGoatCoreClient {
    /// The library item of one thread attachment (`GET /api/media-gen/library?attachmentId=&threadId=`).
    func mediaLibraryItem(attachmentID: String, thread: GoatThreadRef) async throws -> MediaLibraryItem? {
        let target = try resolveMediaStudioHttpTarget(environmentId: thread.environmentId)
        let threadID = LiveThreadRuntimeStore.normalizeBareThreadID(thread.threadId)
        var query = URLComponents()
        query.queryItems = [URLQueryItem(name: "attachmentId", value: attachmentID), URLQueryItem(name: "threadId", value: threadID)]
        let path = Self.appendingMediaMachineQuery(
            "/api/media-gen/library?\(query.percentEncodedQuery ?? "")", machineNodeID: target.remoteMachineNodeID
        )
        let root = try await performPenHttpJSON(environmentID: target.transportEnvironmentID, method: "GET", path: path)
        guard let item = (root["items"] as? [[String: Any]])?.first, item["attachmentId"] as? String == attachmentID,
              let id = item["id"] as? String, let inputPath = (item["inputPath"] as? String)?.feedTrimmedNonEmpty else { return nil }
        return MediaLibraryItem(
            id: id, kind: (item["kind"] as? String).flatMap(MediaKind.init(rawValue:)) ?? .image, prompt: (item["prompt"] as? String) ?? "",
            inputPath: inputPath, url: item["url"] as? String, thumbUrl: item["thumbUrl"] as? String
        )
    }
}

// MARK: - Views

/// The card in the feed, with the thread's client and navigator behind its buttons.
struct ThreadMediaGenFeedItemView: View {
    @Environment(\.threadMcpAppContext) private var feedContext
    @Environment(\.goatActiveThreadRef) private var threadRef
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    let media: ThreadMediaGenCardModel
    @State private var opening: Task<Void, Never>?

    var body: some View {
        let studio = studioAction
        ThreadMediaGenCardView(
            media: media,
            onReuse: studio.map { open in { open(.reuse) } },
            onEdit: Self.offersEdit(media) ? studio.map { open in { open(.edit) } } : nil
        )
        .onDisappear { opening?.cancel() }
    }

    /// RN `MobileMediaGenCard.tsx` offers Edit on every finished generation. A video opens the studio on its settings:
    /// the host's image edit takes no video source.
    static func offersEdit(_ media: ThreadMediaGenCardModel) -> Bool { media.status == .completed }

    /// Nil while Media Studio cannot open here, so the card shows no dead buttons.
    private var studioAction: ((ThreadMediaGenStudio.Intent) -> Void)? {
        guard let navigator, navigator.canOpen(.mediaStudio), let threadRef, let client = feedContext?.viewModel.client else { return nil }
        return { intent in
            opening?.cancel()
            opening = Task { await ThreadMediaGenStudio.open(media, intent: intent, client: client, thread: threadRef, navigator: navigator) }
        }
    }
}

/// A generated image or video (RN `MobileMediaGenCard.tsx`): heading and model, the picture, its facts and prompt.
struct ThreadMediaGenCardView: View {
    @Environment(\.goatPalette) private var palette
    let media: ThreadMediaGenCardModel
    let onReuse: (() -> Void)?
    let onEdit: (() -> Void)?

    private var modelLabel: String {
        MediaStudioLogic.formatMediaModelLabel(provider: media.provider, modelId: media.model, capabilities: nil)
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Text(media.heading)
                    .goatFont(.badge, emphasized: true)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if !modelLabel.isEmpty { chip(modelLabel) }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
            stage
            VStack(alignment: .leading, spacing: 8) {
                if !media.chips.isEmpty {
                    ThreadWrappingButtons { ForEach(media.chips, id: \.self) { chip($0) } }
                }
                if let prompt = media.prompt {
                    Text(prompt)
                        .font(.caption)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(3)
                }
                if onReuse != nil || onEdit != nil {
                    HStack(spacing: 8) {
                        if let onReuse { button(ThreadLiveFeedL10n.reuse, action: onReuse) }
                        if let onEdit { button(ThreadLiveFeedL10n.edit, action: onEdit) }
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
        }
        .background(shape.fill(palette.card.color))
        .clipShape(shape)
        .overlay(shape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        .padding(.bottom, 8)
    }

    @ViewBuilder
    private var stage: some View {
        switch media.status {
        case .running:
            ZStack(alignment: .bottomLeading) {
                palette.groupedCard.color
                ThreadShimmerLabel(media.heading, glyph: nil).padding(12)
            }
            .aspectRatio(media.aspect, contentMode: .fit)
        case .failed, .interrupted:
            Text(MediaStudioLogic.sanitizeError(media.errorMessage, fallback: media.heading))
                .font(.caption)
                .foregroundStyle(palette.foreground.color)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(12)
                .background(palette.groupedCard.color)
        case .completed:
            ThreadMediaGenPreview(media: media)
                .padding(8)
                .frame(maxWidth: .infinity)
                .background(palette.groupedCard.color)
        }
    }

    private func chip(_ text: String) -> some View {
        Text(text)
            .font(.caption)
            .monospacedDigit()
            .foregroundStyle(palette.foregroundMuted.color)
            .lineLimit(1)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(palette.groupedCard.color))
    }

    private func button(_ title: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.caption.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 14)
                .frame(minHeight: 32)
                .background(Capsule().fill(palette.groupedCard.color))
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

/// The picture of a finished card. A tap opens the thread's media viewer.
private struct ThreadMediaGenPreview: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.sentAttachmentLoader) private var attachmentLoader
    @Environment(\.goatActiveThreadRef) private var threadRef
    @Environment(\.threadMcpAppContext) private var feedContext
    let media: ThreadMediaGenCardModel
    @State private var isPresented = false
    @State private var outputImages: [ThreadToolImage]?

    private static let imageHeight: CGFloat = 240

    var body: some View {
        switch media.preview {
        case .attachment(let id, let mimeType):
            if let video = media.playableVideo {
                if let attachmentLoader, let threadRef {
                    ThreadMediaGenVideo(media: media, video: video, loader: attachmentLoader, thread: threadRef, height: Self.imageHeight)
                } else {
                    unavailable
                }
            } else {
                attachmentPreview(ThreadMessageAttachment(id: id, kind: .image, name: fileName, mimeType: mimeType, sizeBytes: 0))
            }
        case .workspace(let path):
            workspacePreview(path)
        case .toolOutput:
            toolOutputPreview
        case .none:
            unavailable
        }
    }

    private var fileName: String {
        media.savedPath.map { ($0 as NSString).lastPathComponent } ?? "image.png"
    }

    @ViewBuilder
    private func attachmentPreview(_ attachment: ThreadMessageAttachment) -> some View {
        if let attachmentLoader, let threadRef {
            Button { isPresented = true } label: {
                WorkItemImageThumbnail(
                    image: .attachment(ThreadScreenCellImage(attachmentID: attachment.id, mimeType: attachment.mimeType)),
                    loader: attachmentLoader, threadRef: threadRef, height: Self.imageHeight
                )
            }
            .buttonStyle(.plain)
            .accessibilityLabel(media.prompt ?? media.heading)
            .accessibilityHint(ThreadLiveFeedL10n.openPreview)
            #if os(iOS)
            .fullScreenCover(isPresented: $isPresented) { gallery(attachment, attachmentLoader, threadRef) }
            #else
            .sheet(isPresented: $isPresented) { gallery(attachment, attachmentLoader, threadRef) }
            #endif
        } else {
            unavailable
        }
    }

    private func gallery(_ attachment: ThreadMessageAttachment, _ loader: any SentAttachmentLoading, _ thread: GoatThreadRef) -> some View {
        SentImageViewer(attachments: [attachment], selected: attachment.id, loader: loader, thread: thread)
    }

    private func workspacePreview(_ path: String) -> some View {
        ThreadMarkdownImageGallery(images: [ThreadMarkdownImage(
            alt: media.prompt ?? media.heading, source: path.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? path
        )])
    }

    @ViewBuilder
    private var toolOutputPreview: some View {
        Group {
            if let outputImages {
                if !outputImages.isEmpty {
                    ThreadToolImageStrip(images: outputImages, loader: attachmentLoader, threadRef: threadRef, height: Self.imageHeight)
                        .accessibilityElement(children: .contain)
                        .accessibilityLabel(media.prompt ?? media.heading)
                } else if let path = media.savedPath {
                    workspacePreview(path)
                } else {
                    unavailable
                }
            } else {
                // As tall as the picture that replaces it, so the card does not jump.
                ProgressView().controlSize(.small).frame(maxWidth: .infinity).frame(height: Self.imageHeight)
            }
        }
        .task(id: media.itemID) { await loadOutputImages() }
    }

    private func loadOutputImages() async {
        guard outputImages == nil else { return }
        guard let model = feedContext?.viewModel, let client = model.client as? any GoatCoreTurnItemDetailClient else {
            outputImages = []
            return
        }
        let json = try? await client.loadTurnItemRawJSON(threadID: model.inlineDiffScopedThreadID, itemID: media.itemID, runID: nil)
        guard !Task.isCancelled else { return }
        let activity = ThreadFeedActivity(id: media.itemID, createdAt: Date(timeIntervalSince1970: 0), runID: nil, kind: .dynamicTool, lifecycle: .completed)
        let parsed = json.map { ThreadToolImageParser.fetchedDetail(rawJSON: $0, activity: activity) }
        outputImages = ThreadToolImage.merged(
            [parsed?.images ?? [], (parsed?.detail?.images ?? []).map { ThreadToolImage($0) }], drawsPaths: true
        )
    }

    private var unavailable: some View {
        Text(ThreadLiveFeedL10n.previewUnavailable)
            .font(.caption)
            .foregroundStyle(palette.foregroundMuted.color)
            .frame(maxWidth: .infinity, minHeight: 56)
    }
}


/// A finished video. It loads on the first tap, because even a poster needs the whole file, and then plays in the thread's
/// media viewer.
private struct ThreadMediaGenVideo: View {
    @Environment(\.goatPalette) private var palette
    let media: ThreadMediaGenCardModel
    let video: ThreadMessageAttachment
    let loader: any SentAttachmentLoading
    let thread: GoatThreadRef
    let height: CGFloat
    @State private var file: SentAttachmentFile?
    @State private var isLoading = false
    @State private var failed = false
    @State private var isPresented = false
    @StateObject private var viewerLoader = ThreadMediaLoader(loadWorkspace: nil)

    var body: some View {
        Button {
            if file != nil { isPresented = true } else { isLoading = true }
        } label: { tile }
            .buttonStyle(.plain)
            .disabled(isLoading)
            .accessibilityLabel(media.prompt ?? media.heading)
            .accessibilityValue(isLoading ? ThreadLiveFeedL10n.loadingVideo : (failed ? ThreadLiveFeedL10n.videoFailed : ""))
            .accessibilityHint(ThreadLiveFeedL10n.playsVideo)
            .task(id: isLoading) { await load() }
            .threadMediaViewer(
                isPresented: $isPresented,
                items: file.map { [ThreadMediaItem(id: 0, title: video.name, source: .localExport($0.url), kind: .video)] } ?? [],
                index: 0, loader: viewerLoader
            )
    }

    private var tile: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 8, style: .continuous).fill(palette.recessedTray.color)
            if isLoading {
                ProgressView().controlSize(.small)
            } else {
                VStack(spacing: 8) {
                    Image(systemName: "play.fill")
                        .font(.system(size: 20, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                    if failed {
                        Text(ThreadLiveFeedL10n.videoFailed)
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .multilineTextAlignment(.center)
                    }
                }
                .padding(12)
            }
        }
        .aspectRatio(media.aspect, contentMode: .fit)
        .frame(maxHeight: height)
    }

    private func load() async {
        guard isLoading else { return }
        failed = false
        do {
            let data = try await loader.loadSentAttachment(thread: thread, attachment: video)
            try Task.checkCancellation()
            let name = video.name
            let loaded = try await Task.detached(priority: .userInitiated) { try SentAttachmentFile(data: data, name: name) }.value
            guard try await AVURLAsset(url: loaded.url).load(.isPlayable) else { throw CocoaError(.fileReadCorruptFile) }
            try Task.checkCancellation()
            file = loaded
            isPresented = true
        } catch {
            // Scrolling away cancels the load, which is no failure.
            failed = !Task.isCancelled && !(error is CancellationError)
        }
        isLoading = false
    }
}
