import SwiftUI

private struct GoatActiveThreadRefEnvironmentKey: EnvironmentKey {
    static let defaultValue: GoatThreadRef? = nil
}

public extension EnvironmentValues {
    /// Active thread reference for feed attachment routes when a screen supplies it explicitly.
    var goatActiveThreadRef: GoatThreadRef? {
        get { self[GoatActiveThreadRefEnvironmentKey.self] }
        set { self[GoatActiveThreadRefEnvironmentKey.self] = newValue }
    }
}

/// Collage layout mode matching RN `MessageImageCollage` (`apps/mobile/src/features/threads/MessageImageCollage.tsx`).
public enum ThreadMessageAttachmentCollageMode: String, Sendable, Equatable, Hashable {
    case single
    case pair
    case triple
    case grid
}

/// One resolved attachment presentation entry matching RN `renderMessageEntry.tsx` / `MessageAttachments.tsx`.
public struct ThreadMessageAttachmentEntry: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let attachment: ThreadMessageAttachment
    public let title: String
    public let subtitle: String?
    public let placeholderLabel: String?
    public let accessibilityLabel: String
    public let accessibilityValue: String?
    public let tapRoute: GoatRoute?

    public init(
        id: String,
        attachment: ThreadMessageAttachment,
        title: String,
        subtitle: String?,
        placeholderLabel: String?,
        accessibilityLabel: String,
        accessibilityValue: String?,
        tapRoute: GoatRoute?
    ) {
        self.id = id
        self.attachment = attachment
        self.title = title
        self.subtitle = subtitle
        self.placeholderLabel = placeholderLabel
        self.accessibilityLabel = accessibilityLabel
        self.accessibilityValue = accessibilityValue
        self.tapRoute = tapRoute
    }
}

/// Renders a user message's attachments matching RN `renderMessageEntry.tsx:81, 262-265, 310-409`,
/// `MessageImageCollage`, `MessageAttachmentImage`, `MessageAttachmentFile`, and `MessageAttachmentUnknown`.
/// Loads sent images through the optional environment loader, keeping local previews first.
public struct ThreadMessageAttachmentsView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.sentAttachmentLoader) private var sentAttachmentLoader
    @Environment(\.sentAttachmentHostOffline) private var hostOffline
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @Environment(\.goatActiveThreadRef) private var environmentThreadRef: GoatThreadRef?

    public let attachments: [ThreadMessageAttachment]
    public let threadRef: GoatThreadRef?
    public let inlineAttachmentIDs: Set<String>
    @State private var preview: ThreadMessageAttachment?

    public static var imageUnavailableLabel: String { GoatL10n.sourceText("Image unavailable") }
    private static let maxCollageWidth: CGFloat = 320
    private static let singleImageCornerRadius: CGFloat = 18
    private static let multiImageCornerRadius: CGFloat = 20
    private static let multiImageRowHeight: CGFloat = 192
    private static let gridImageRowHeight: CGFloat = 96
    private static let minLoneAspectRatio: CGFloat = 0.6
    private static let maxLoneAspectRatio: CGFloat = 2.0
    private static let defaultLoneAspectRatio: CGFloat = 4.0 / 3.0
    private static let fileCardMaxWidth: CGFloat = 320

    public init(attachments: [ThreadMessageAttachment], threadRef: GoatThreadRef? = nil, inlineAttachmentIDs: Set<String> = []) {
        self.inlineAttachmentIDs = inlineAttachmentIDs
        self.attachments = attachments
        self.threadRef = threadRef
    }

    private var resolvedThreadRef: GoatThreadRef? {
        threadRef ?? environmentThreadRef ?? Self.activeThreadRef(in: navigator)
    }

    private var fileLoader: (any SentAttachmentLoading)? {
        sentAttachmentLoader ?? (hostOffline ? OfflineAttachmentLoader() : nil)
    }

    public var body: some View {
        let visible = SentMediaPresentation.visible(attachments, inline: inlineAttachmentIDs)
        let resolvedEntries = Self.entries(for: visible, navigator: fileLoader == nil ? nil : navigator, threadRef: resolvedThreadRef)
        let imageEntries = resolvedEntries.filter { $0.attachment.kind == .image }
        let otherEntries = resolvedEntries.filter { $0.attachment.kind != .image }

        if !resolvedEntries.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                if !inlineAttachmentIDs.isEmpty && !imageEntries.isEmpty {
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 96, maximum: 96), spacing: 8)], alignment: .leading, spacing: 8) {
                        ForEach(imageEntries) { entry in
                            imageTile(entry, fillSlot: true)
                                .frame(width: 96, height: 96)
                                .clipShape(RoundedRectangle(cornerRadius: 14))
                        }
                    }
                } else if !imageEntries.isEmpty {
                    imageCollage(imageEntries)
                }
                ForEach(otherEntries) { entry in
                    switch SentMediaPresentation.kind(entry.attachment) {
                    case .file, .pdf, .audio, .video:
                        fileCard(entry)
                    case .unknown:
                        unknownRow(entry)
                    case .gallery:
                        EmptyView()
                    }
                }
            }
            #if os(iOS)
            .fullScreenCover(item: $preview) { item in gallery(item) }
            #else
            .sheet(item: $preview) { item in gallery(item) }
            #endif
        }
    }

    @ViewBuilder private func gallery(_ item: ThreadMessageAttachment) -> some View {
        if let thread = resolvedThreadRef, let loader = sentAttachmentLoader {
            if item.kind == .image {
                SentImageViewer(attachments: attachments, selected: item.id, loader: loader, thread: thread)
            } else {
                SentMediaGallery(thread: thread, items: [item], loader: loader, selected: item.id)
            }
        }
    }

    // MARK: - RN Presentation & Routing Rules

    public static func collageMode(imageCount: Int) -> ThreadMessageAttachmentCollageMode {
        switch imageCount {
        case ...1: .single
        case 2: .pair
        case 3: .triple
        default: .grid
        }
    }

    /// RN `formatAttachmentSize` (`packages/client-runtime/src/state/attachments.ts:192-197`).
    public static func formatSize(_ sizeBytes: Int) -> String {
        let clamped = max(0, sizeBytes)
        if clamped == 0 { return GoatL10n.sourceText("0 bytes") }
        let kilobytes = max(1, (clamped + 1_023) / 1_024)
        if kilobytes >= 1_024 {
            let megabytes = Double(clamped) / (1_024.0 * 1_024.0)
            return String(format: "%.1f MB", locale: Locale(identifier: "en_US_POSIX"), megabytes)
        }
        return "\(kilobytes) KB"
    }

    /// RN `isPdfFile` (`apps/mobile/src/lib/filePreview.ts:7-11`).
    public static func isPDF(_ attachment: ThreadMessageAttachment) -> Bool {
        let mime = attachment.mimeType
            .split(separator: ";", maxSplits: 1, omittingEmptySubsequences: false)
            .first?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased() ?? ""
        if !mime.isEmpty, mime != "application/octet-stream" {
            return mime == "application/pdf"
        }
        let stripped = attachment.name
            .split(whereSeparator: { $0 == "?" || $0 == "#" })
            .first
            .map(String.init) ?? attachment.name
        return stripped.lowercased().hasSuffix(".pdf")
    }

    /// RN `fileTypeLabel` (`apps/mobile/src/features/threads/thread-feed/MessageAttachments.tsx:46-48`).
    public static func fileTypeLabel(for attachment: ThreadMessageAttachment) -> String {
        if isPDF(attachment) { return "PDF" }
        if let match = attachment.name.range(of: #"\.([A-Za-z0-9]{1,8})$"#, options: .regularExpression) {
            return attachment.name[match].dropFirst().uppercased()
        }
        return GoatL10n.sourceText("File")
    }

    /// Active thread reference from the topmost thread-scoped route on `navigator`.
    @MainActor
    public static func activeThreadRef(in navigator: GoatNavigator?) -> GoatThreadRef? {
        guard let navigator else { return nil }
        for layer in navigator.presentations.reversed() {
            if let ref = layer.path.reversed().compactMap(\.threadRef).first ?? layer.root.threadRef {
                return ref
            }
        }
        return navigator.path.reversed().compactMap(\.threadRef).first
    }

    /// Returns the attachment route only when `navigator.canOpen(.threadAttachment)` is true,
    /// a thread reference is known, and the attachment kind is `.image` or `.file`.
    @MainActor
    public static func tapRoute(
        for attachment: ThreadMessageAttachment,
        navigator: GoatNavigator?,
        threadRef: GoatThreadRef? = nil
    ) -> GoatRoute? {
        guard attachment.kind == .image || attachment.kind == .file else { return nil }
        guard let navigator, navigator.canOpen(.threadAttachment) else { return nil }
        guard let resolvedRef = threadRef ?? activeThreadRef(in: navigator) else { return nil }
        return .threadAttachment(resolvedRef, attachmentId: attachment.id)
    }

    /// Resolves one presentation entry per attachment in RN's order: images first, then non-images.
    @MainActor
    public static func entries(
        for attachments: [ThreadMessageAttachment],
        navigator: GoatNavigator? = nil,
        threadRef: GoatThreadRef? = nil
    ) -> [ThreadMessageAttachmentEntry] {
        let images = attachments.filter { $0.kind == .image }
        let others = attachments.filter { $0.kind != .image }
        return (images + others).map { attachment in
            let route = tapRoute(for: attachment, navigator: navigator, threadRef: threadRef)
            switch attachment.kind {
            case .image:
                let hasPreview = attachment.localPreviewData.map { GoatImageCache.hasValidImageHeader(in: $0) } ?? false
                return ThreadMessageAttachmentEntry(
                    id: attachment.id,
                    attachment: attachment,
                    title: attachment.name,
                    subtitle: nil,
                    placeholderLabel: hasPreview ? nil : imageUnavailableLabel,
                    accessibilityLabel: route != nil ? GoatL10n.sourceText("Open \(attachment.name)") : attachment.name,
                    accessibilityValue: hasPreview ? nil : imageUnavailableLabel,
                    tapRoute: route
                )
            case .file:
                let typeLabel = fileTypeLabel(for: attachment)
                let sizeLabel = formatSize(attachment.sizeBytes)
                return ThreadMessageAttachmentEntry(
                    id: attachment.id,
                    attachment: attachment,
                    title: attachment.name,
                    subtitle: "\(typeLabel) · \(sizeLabel)",
                    placeholderLabel: nil,
                    accessibilityLabel: route != nil ? GoatL10n.sourceText("Open \(attachment.name)") : attachment.name,
                    accessibilityValue: "\(typeLabel), \(sizeLabel)",
                    tapRoute: route
                )
            case .unknown:
                return ThreadMessageAttachmentEntry(
                    id: attachment.id,
                    attachment: attachment,
                    title: attachment.name,
                    subtitle: nil,
                    placeholderLabel: nil,
                    accessibilityLabel: attachment.name,
                    accessibilityValue: nil,
                    tapRoute: nil
                )
            }
        }
    }

    // MARK: - Image Collage

    @ViewBuilder
    private func imageCollage(_ images: [ThreadMessageAttachmentEntry]) -> some View {
        let hairline = GoatTokens.Layout.hairlineWidth
        switch Self.collageMode(imageCount: images.count) {
        case .single:
            if let first = images.first {
                let ratio = Self.clampedAspectRatio(Self.previewAspectRatio(for: first.attachment))
                // Reserve deterministic aspect-ratio geometry via `Color.clear` + overlay so loading,
                // decoding, and decoded photo states keep identical intrinsic height (zero feed jump).
                Color.clear
                    .aspectRatio(ratio, contentMode: .fit)
                    .frame(maxWidth: Self.maxCollageWidth)
                    .overlay {
                        imageTile(first, fillSlot: true)
                    }
                    .clipShape(RoundedRectangle(cornerRadius: Self.singleImageCornerRadius, style: .continuous))
            }
        case .pair:
            HStack(spacing: hairline) {
                ForEach(images) { entry in
                    imageTile(entry, fillSlot: true)
                }
            }
            .frame(maxWidth: Self.maxCollageWidth)
            .frame(height: Self.multiImageRowHeight)
            .clipShape(RoundedRectangle(cornerRadius: Self.multiImageCornerRadius, style: .continuous))
        case .triple:
            let primary = images[0]
            let rightColumn = Array(images.dropFirst().prefix(2))
            TripleCollageSplitLayout(spacing: hairline) {
                imageTile(primary, fillSlot: true)
                VStack(spacing: hairline) {
                    ForEach(rightColumn) { entry in
                        imageTile(entry, fillSlot: true)
                    }
                }
            }
            .frame(maxWidth: Self.maxCollageWidth)
            .frame(height: Self.multiImageRowHeight)
            .clipShape(RoundedRectangle(cornerRadius: Self.multiImageCornerRadius, style: .continuous))
        case .grid:
            let rows = Self.partitionGridRows(images)
            VStack(spacing: hairline) {
                ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                    HStack(spacing: hairline) {
                        ForEach(row) { entry in
                            imageTile(entry, fillSlot: true)
                        }
                    }
                    .frame(height: Self.gridImageRowHeight)
                }
            }
            .frame(maxWidth: Self.maxCollageWidth)
            .clipShape(RoundedRectangle(cornerRadius: Self.multiImageCornerRadius, style: .continuous))
        }
    }

    private func imageTile(
        _ entry: ThreadMessageAttachmentEntry,
        fillSlot: Bool
    ) -> some View {
        let localPreviewData = entry.attachment.localPreviewData.flatMap { GoatImageCache.hasValidImageHeader(in: $0) ? $0 : nil }
        return SentAttachmentTileLoader(
            attachment: entry.attachment,
            thread: resolvedThreadRef,
            loader: sentAttachmentLoader,
            hasPreview: localPreviewData != nil
        ) { state, retry in
            let activeData: Data? = {
                if let localPreviewData { return localPreviewData }
                if case .loaded(let data) = state { return data }
                return nil
            }()
            let isRemoteLoading = state == .loading || (localPreviewData == nil && state == .idle && sentAttachmentLoader != nil && resolvedThreadRef != nil)
            let isRemoteEmptyLoaded: Bool = {
                guard localPreviewData == nil, case .loaded(let data) = state else { return false }
                return data.isEmpty
            }()
            let isRemoteFailed = (localPreviewData == nil && state == .failed) || isRemoteEmptyLoaded
            AttachmentCachedDecodedTile(
                data: activeData,
                maxPixelDimension: Self.attachmentMaxPixelDimension,
                isRemoteLoading: isRemoteLoading,
                isRemoteFailed: isRemoteFailed,
                fillSlot: fillSlot,
                entry: entry,
                canRetry: sentAttachmentLoader != nil && resolvedThreadRef != nil,
                canOpenPreview: sentAttachmentLoader != nil && resolvedThreadRef != nil,
                onRetry: retry,
                onPreview: { preview = entry.attachment }
            )
        }
        // The loader comes and goes with the connection. The tile keeps its picture, and its count of tries, across that.
        .id(SentAttachmentTileIdentity(thread: resolvedThreadRef, attachment: entry.attachment, hasLoader: true))
    }

    // MARK: - File Card

    private func fileCardFace(_ entry: ThreadMessageAttachmentEntry, status: SentFileStatus?) -> some View {
        HStack(spacing: 12) {
            ZStack {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(palette.groupedCard.color)
                GoatFileEntryGlyph(path: entry.attachment.name, kind: .file, size: 26)
            }
            .frame(width: 40, height: 48)

            VStack(alignment: .leading, spacing: 4) {
                Text(entry.title)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.foreground.color)
                    .multilineTextAlignment(.leading)
                    .lineLimit(2)
                if let subtitle = status?.label ?? entry.subtitle {
                    Text(subtitle)
                        .font(.system(size: 12, weight: .regular))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                        .lineLimit(status == nil ? 1 : 2)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            if entry.tapRoute != nil {
                // Room for the save button, which SentAttachmentActions lays over the card.
                Color.clear.frame(width: SentAttachmentSaveButton.size - 12, height: 1)
            }
        }
        .padding(12)
        .frame(maxWidth: Self.fileCardMaxWidth, alignment: .leading)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .contentShape(Rectangle())
    }

    @ViewBuilder
    private func fileCard(_ entry: ThreadMessageAttachmentEntry) -> some View {
        if let route = entry.tapRoute, let navigator, let thread = resolvedThreadRef, let loader = fileLoader {
            SentAttachmentActions(thread: thread, item: entry.attachment, loader: loader) {
                if Self.isPDF(entry.attachment) { preview = entry.attachment } else {
                    SentAttachmentScreen.opened = entry.attachment
                    _ = navigator.navigate(route)
                }
            } label: { fileCardFace(entry, status: $0) }
            .id(SentAttachmentTileIdentity(thread: thread, attachment: entry.attachment, hasLoader: true))
            .padding(.vertical, 4)
            .accessibilityValue(entry.accessibilityValue ?? "")
        } else {
            fileCardFace(entry, status: nil)
                .padding(.vertical, 4)
                .accessibilityElement(children: .combine)
                .accessibilityLabel(entry.accessibilityLabel)
                .accessibilityValue(entry.accessibilityValue ?? "")
        }
    }

    // MARK: - Unknown Attachment Row

    private func unknownRow(_ entry: ThreadMessageAttachmentEntry) -> some View {
        HStack(spacing: 8) {
            GoatFileEntryGlyph(path: entry.attachment.name, kind: .file, size: 16)
            Text(entry.title)
                .font(.system(size: 14, weight: .regular))
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(entry.accessibilityLabel)
    }

    // MARK: - Helpers

    nonisolated static let attachmentMaxPixelDimension = 960

    private static func previewAspectRatio(for attachment: ThreadMessageAttachment) -> CGFloat? {
        guard let data = attachment.localPreviewData, !data.isEmpty else { return nil }
        let key = GoatImageCache.dataCacheKey(for: data, maxPixelDimension: attachmentMaxPixelDimension)
        if let cached = GoatImageCache.shared.cachedImage(forKey: key) {
            return cached.aspectRatio
        }
        if let pixelSize = GoatImageCache.imagePixelSize(in: data), pixelSize.height > 0 {
            return pixelSize.width / pixelSize.height
        }
        return nil
    }

    private static func clampedAspectRatio(_ ratio: CGFloat?) -> CGFloat {
        guard let ratio, ratio.isFinite, ratio > 0 else { return defaultLoneAspectRatio }
        return min(maxLoneAspectRatio, max(minLoneAspectRatio, ratio))
    }

    private static func partitionGridRows<T>(_ items: [T]) -> [[T]] {
        stride(from: 0, to: items.count, by: 2).map { index in
            Array(items[index..<min(index + 2, items.count)])
        }
    }
}

/// Single-pass 3:2 horizontal split layout for RN's 3-image collage (`flex: 3` + `flex: 2`, zero `GeometryReader`).
private struct TripleCollageSplitLayout: Layout {
    let spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        CGSize(width: proposal.width ?? 320, height: proposal.height ?? 192)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard subviews.count == 2 else { return }
        let usableWidth = max(0, bounds.width - spacing)
        let primaryWidth = floor(usableWidth * 0.6)
        let secondaryWidth = max(0, usableWidth - primaryWidth)
        subviews[0].place(
            at: bounds.origin,
            anchor: .topLeading,
            proposal: ProposedViewSize(width: primaryWidth, height: bounds.height)
        )
        subviews[1].place(
            at: CGPoint(x: bounds.minX + primaryWidth + spacing, y: bounds.minY),
            anchor: .topLeading,
            proposal: ProposedViewSize(width: secondaryWidth, height: bounds.height)
        )
    }
}

public extension View {
    /// Stacks a user message's attachments above its body with RN's `gap-2` (`8pt`), adding nothing when empty.
    @ViewBuilder
    func threadMessageAttachments(
        _ attachments: [ThreadMessageAttachment],
        threadRef: GoatThreadRef? = nil,
        inlineAttachmentIDs: Set<String> = [],
        isOnPhone: Bool = false
    ) -> some View {
        if SentMediaPresentation.visible(attachments, inline: inlineAttachmentIDs).isEmpty {
            self
        } else {
            VStack(alignment: .leading, spacing: 8) {
                let files = ThreadMessageAttachmentsView(
                    attachments: attachments, threadRef: threadRef, inlineAttachmentIDs: inlineAttachmentIDs
                )
                // Not on the host yet, so a file has no page there to open.
                if isOnPhone { files.environment(nil as GoatNavigator?) } else { files }
                self
            }
        }
    }
}

private struct SentAttachmentTileLoader<Content: View>: View {
    @Environment(\.sentAttachmentConnection) private var connection
    let attachment: ThreadMessageAttachment
    let thread: GoatThreadRef?
    let loader: (any SentAttachmentLoading)?
    let hasPreview: Bool
    @ViewBuilder let content: (SentAttachmentImageModel.State, @escaping () -> Void) -> Content
    @State private var model = SentAttachmentImageModel()
    @State private var retryCount = 0

    private struct Identity: Hashable {
        let thread: GoatThreadRef?
        let attachment: ThreadMessageAttachment
        let hasLoader: Bool
        let retry: Int
        let connection: String?
    }

    var body: some View {
        content(model.state) { retryCount += 1 }
            .task(id: Identity(
                thread: thread, attachment: attachment, hasLoader: loader != nil, retry: retryCount, connection: connection
            )) {
                guard !hasPreview, let loader, let thread else { return }
                await model.follow(loader: loader, thread: thread, attachment: attachment, connection: connection, retry: retryCount)
            }
    }
}

private struct SentAttachmentTileIdentity: Hashable {
    let thread: GoatThreadRef?
    let attachment: ThreadMessageAttachment
    let hasLoader: Bool
}

/// Off-main-thread cached decoder tile for message image attachments (avoids synchronous image decoding in `body`).
private struct AttachmentCachedDecodedTile: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let data: Data?
    let maxPixelDimension: Int
    let isRemoteLoading: Bool
    let isRemoteFailed: Bool
    let fillSlot: Bool
    let entry: ThreadMessageAttachmentEntry
    let canRetry: Bool
    let canOpenPreview: Bool
    let onRetry: () -> Void
    let onPreview: () -> Void

    @State private var decodedImage: GoatCachedImage?
    @State private var decodedKey: String?
    @State private var decodeFailedKey: String?

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        let key = data.flatMap { $0.isEmpty ? nil : GoatImageCache.dataCacheKey(for: $0, maxPixelDimension: maxPixelDimension) }
        let cached = (key != nil && decodedKey == key ? decodedImage : nil)
            ?? key.flatMap { GoatImageCache.shared.cachedImage(forKey: $0) }
        let isDecoding = key != nil && cached == nil && decodeFailedKey != key
        let failed = isRemoteFailed || (key != nil && decodeFailedKey == key)

        let tile = ZStack {
            palette.foreground.color.opacity(0.15)
            if let cached {
                cached.swiftUIImage.resizable().scaledToFill()
            } else if isRemoteLoading || isDecoding {
                ProgressView().accessibilityLabel(GoatL10n.sourceText("Loading image", locale: effectiveLocale))
            } else {
                Text(ThreadMessageAttachmentsView.imageUnavailableLabel)
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                    .padding(.horizontal, 8)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: fillSlot ? .infinity : nil)
        .clipped()

        Group {
            if failed, canRetry {
                Button(action: onRetry) {
                    tile.overlay(alignment: .bottom) { Text(GoatL10n.sourceText("Retry", locale: effectiveLocale)).font(.caption).padding(6) }
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Retry loading \(entry.title)", locale: effectiveLocale))
            } else if cached != nil, canOpenPreview {
                Button(action: onPreview) { tile }
                    .buttonStyle(.plain)
                    .accessibilityLabel(entry.accessibilityLabel)
                    .accessibilityAddTraits(.isImage)
            } else {
                tile.accessibilityElement(children: .combine)
                    .accessibilityLabel(entry.accessibilityLabel)
                    .accessibilityAddTraits(.isImage)
            }
        }
        .task(id: key) {
            guard let data, !data.isEmpty, let key else {
                decodedKey = nil
                decodedImage = nil
                decodeFailedKey = nil
                return
            }
            if let hit = GoatImageCache.shared.cachedImage(forKey: key) {
                decodedKey = key
                decodedImage = hit
                decodeFailedKey = nil
                return
            }
            let result = await GoatImageCache.shared.decode(
                data: data,
                key: key,
                maxPixelDimension: maxPixelDimension
            )
            guard !Task.isCancelled else { return }
            if let result {
                decodedKey = key
                decodedImage = result
                decodeFailedKey = nil
            } else {
                decodedKey = nil
                decodedImage = nil
                decodeFailedKey = key
            }
        }
    }
}
