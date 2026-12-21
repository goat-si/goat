import SwiftUI

/// Animated pulse shimmer overlay matching RN `StudioShimmerOverlay` (`MobileMediaStudioScreen.tsx:40-82`).
public struct MediaStudioShimmerOverlay: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var isHighOpacity: Bool = false

    public let isActive: Bool
    public let cornerRadius: CGFloat

    public init(isActive: Bool = true, cornerRadius: CGFloat = 12) {
        self.isActive = isActive
        self.cornerRadius = cornerRadius
    }

    public var body: some View {
        let shimmerFill = RNWorkspaceSurfaces.isDark(palette) ? palette.card.color : palette.groupedCard.color
        RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
            .fill(shimmerFill)
            .opacity(isActive && !reduceMotion ? (isHighOpacity ? 0.72 : 0.34) : 0.34)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
            .onAppear { updatePulse() }
            .onChange(of: isActive) { _, _ in updatePulse() }
            .onChange(of: reduceMotion) { _, _ in updatePulse() }
    }

    private func updatePulse() {
        if !isActive || reduceMotion {
            withAnimation(nil) { isHighOpacity = false }
            return
        }
        isHighOpacity = false
        withAnimation(.easeInOut(duration: 0.72).repeatForever(autoreverses: true)) {
            isHighOpacity = true
        }
    }
}

/// Asymmetric 2-column loading skeleton matching RN `StudioSkeletonGrid` (`MobileMediaStudioScreen.tsx:84-105`).
public struct MediaStudioSkeletonGrid: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    public init() {}

    public var body: some View {
        HStack(alignment: .top, spacing: 8) {
            VStack(spacing: 8) {
                skeletonTile(height: 192)
                skeletonTile(height: 144)
            }
            .frame(maxWidth: .infinity)

            VStack(spacing: 8) {
                skeletonTile(height: 144)
                skeletonTile(height: 192)
            }
            .frame(maxWidth: .infinity)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(MediaL10n.loadingLibrary(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
    }

    private func skeletonTile(height: CGFloat) -> some View {
        RoundedRectangle(cornerRadius: 12, style: .continuous)
            .fill(RNWorkspaceSurfaces.cardAlt(for: palette))
            .frame(maxWidth: .infinity)
            .frame(height: height)
            .overlay {
                MediaStudioShimmerOverlay(isActive: true, cornerRadius: 12)
            }
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
}

/// Aspect-proportioned ratio outline glyph matching RN `MediaRatioGlyph` (`mediaRatioGlyph.tsx:9-11`).
public struct MediaRatioGlyphView: View {
    @Environment(\.goatPalette) private var palette
    public let ratio: String
    public let size: CGFloat

    public init(ratio: String, size: CGFloat = 16) {
        self.ratio = ratio
        self.size = size
    }

    public var body: some View {
        let glyphSize = MediaStudioLogic.ratioGlyphSize(ratio, size: size)
        RoundedRectangle(cornerRadius: 2, style: .continuous)
            .strokeBorder(palette.foregroundMuted.color, lineWidth: 1)
            .frame(width: glyphSize.width, height: glyphSize.height)
            .accessibilityHidden(true)
    }
}

/// Cross-platform image renderer supporting inline preview bytes, direct URLs, and host-relative `/api/...` paths.
/// All file I/O, network fetches, and bitmap decompression run off the main thread via `GoatImageCache.shared`.
public struct MediaStudioPlatformImage: View {
    @Environment(\.goatPalette) private var palette
    public let imageData: Data?
    public let urlString: String?
    public let contentMode: ContentMode
    public let urlGeneration: UInt64
    public let maxPixelDimension: Int?
    public let resolveURL: (@MainActor (String) async -> URL?)?

    @State private var resolvedURL: URL?
    @State private var resolvedSourcePath: String?
    @State private var resolvedSourceGeneration: UInt64 = 0
    @State private var loadedImage: GoatCachedImage?
    @State private var loadedKey: String?

    public init(
        imageData: Data? = nil,
        urlString: String? = nil,
        contentMode: ContentMode = .fill,
        urlGeneration: UInt64 = 0,
        maxPixelDimension: Int? = nil,
        resolveURL: (@MainActor (String) async -> URL?)? = nil
    ) {
        self.imageData = imageData
        self.urlString = urlString
        self.contentMode = contentMode
        self.urlGeneration = urlGeneration
        self.maxPixelDimension = maxPixelDimension
        self.resolveURL = resolveURL
    }

    public static func validURL(from raw: String?) -> URL? {
        guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines),
              !trimmed.isEmpty,
              !trimmed.hasPrefix("/"),
              let url = URL(string: trimmed),
              let scheme = url.scheme?.lowercased()
        else { return nil }
        switch scheme {
        case "http", "https":
            return (url.host?.isEmpty == false) ? url : nil
        case "file":
            return url.path.isEmpty ? nil : url
        default:
            return nil
        }
    }

    public static func hasRenderableSource(imageData: Data?, urlString: String?) -> Bool {
        if let imageData, !imageData.isEmpty { return true }
        if validURL(from: urlString) != nil { return true }
        if let trimmed = urlString?.trimmingCharacters(in: .whitespacesAndNewlines), trimmed.hasPrefix("/") {
            return true
        }
        return false
    }

    private var trimmedRelativePath: String? {
        guard let trimmed = urlString?.trimmingCharacters(in: .whitespacesAndNewlines),
              trimmed.hasPrefix("/") else {
            return nil
        }
        return trimmed
    }

    private var activeURL: URL? {
        if let direct = Self.validURL(from: urlString) {
            return direct
        }
        if let path = trimmedRelativePath,
           resolvedSourcePath == path,
           resolvedSourceGeneration == urlGeneration {
            return resolvedURL
        }
        return nil
    }

    public var body: some View {
        let dataKey = imageData.flatMap {
            $0.isEmpty ? nil : GoatImageCache.dataCacheKey(for: $0, maxPixelDimension: maxPixelDimension)
        }
        let key: String? = dataKey ?? activeURL.map {
            GoatImageCache.urlCacheKey(for: $0, maxPixelDimension: maxPixelDimension)
        }
        let taskIdentity: String = dataKey.map { "data|\($0)" }
            ?? "url|\(urlString ?? "")|\(urlGeneration)|\(maxPixelDimension ?? 0)"
        let rendered = (key != nil && loadedKey == key ? loadedImage : nil)
            ?? key.flatMap { GoatImageCache.shared.cachedImage(forKey: $0) }
        Group {
            if let rendered {
                rendered.swiftUIImage.resizable().aspectRatio(contentMode: contentMode)
            } else {
                palette.groupedCard.color
            }
        }
        .task(id: taskIdentity) {
            if let imageData, !imageData.isEmpty, let dataKey {
                resolvedURL = nil
                resolvedSourcePath = nil
                if let hit = GoatImageCache.shared.cachedImage(forKey: dataKey) {
                    loadedKey = dataKey
                    loadedImage = hit
                    return
                }
                let decoded = await GoatImageCache.shared.decode(
                    data: imageData,
                    key: dataKey,
                    maxPixelDimension: maxPixelDimension
                )
                guard !Task.isCancelled else { return }
                loadedKey = dataKey
                loadedImage = decoded
                return
            }

            let targetURL: URL?
            if let direct = Self.validURL(from: urlString) {
                resolvedURL = nil
                resolvedSourcePath = nil
                targetURL = direct
            } else if let path = trimmedRelativePath, let resolveURL {
                if resolvedSourcePath == path, resolvedSourceGeneration == urlGeneration, let existing = resolvedURL {
                    targetURL = existing
                } else {
                    resolvedURL = nil
                    resolvedSourcePath = nil
                    let resolved = await resolveURL(path)
                    guard !Task.isCancelled else { return }
                    resolvedURL = resolved
                    resolvedSourcePath = path
                    resolvedSourceGeneration = urlGeneration
                    targetURL = resolved
                }
            } else {
                resolvedURL = nil
                resolvedSourcePath = nil
                targetURL = nil
            }

            guard let targetURL else {
                loadedKey = nil
                loadedImage = nil
                return
            }
            let urlKey = GoatImageCache.urlCacheKey(for: targetURL, maxPixelDimension: maxPixelDimension)
            if let hit = GoatImageCache.shared.cachedImage(forKey: urlKey) {
                loadedKey = urlKey
                loadedImage = hit
                return
            }
            let decoded = await GoatImageCache.shared.load(
                url: targetURL,
                key: urlKey,
                maxPixelDimension: maxPixelDimension
            )
            guard !Task.isCancelled else { return }
            loadedKey = urlKey
            loadedImage = decoded
        }
    }
}

/// Masonry library tile matching RN `MobileMediaTile` (`MobileMediaTile.tsx:19-102`).
public struct MediaStudioTile: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    public let item: MediaLibraryItem
    public let urlGeneration: UInt64
    public let resolveURL: (@MainActor (String) async -> URL?)?
    public let onTap: () -> Void

    public init(
        item: MediaLibraryItem,
        urlGeneration: UInt64 = 0,
        resolveURL: (@MainActor (String) async -> URL?)? = nil,
        onTap: @escaping () -> Void
    ) {
        self.item = item
        self.urlGeneration = urlGeneration
        self.resolveURL = resolveURL
        self.onTap = onTap
    }

    public var body: some View {
        let ratio = CGFloat(MediaStudioLogic.aspectRatio(ratio: item.aspectRatio, width: item.width, height: item.height))
        Button(action: onTap) {
            Color.clear
                .aspectRatio(ratio, contentMode: .fit)
                .background(palette.groupedCard.color)
                .overlay {
                    if item.kind == .image {
                        MediaStudioPlatformImage(
                            imageData: item.previewImageData,
                            urlString: item.thumbUrl ?? item.url,
                            contentMode: .fill,
                            urlGeneration: urlGeneration,
                            maxPixelDimension: 720,
                            resolveURL: resolveURL
                        )
                        .allowsHitTesting(false)
                    }
                }
                .overlay { if item.kind == .video { videoOverlay } }
                .overlay(alignment: .topTrailing) { if item.saved { savedBadge } }
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        }
        .buttonStyle(MediaStudioPressScaleButtonStyle(pressedScale: 0.975))
        .accessibilityLabel(item.prompt.isEmpty ? MediaL10n.title(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : item.prompt)
        .accessibilityIdentifier("media-tile-\(item.id)")
    }

    private var videoOverlay: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        return ZStack {
            palette.recessedTray.color.opacity(0.65)
            VStack(spacing: 4) {
                Image(systemName: "play")
                    .font(.system(size: 28, weight: .regular))
                    .foregroundStyle(palette.icon.color)
                if let durationMs = item.durationMs {
                    Text(MediaL10n.seconds(Int((Double(durationMs) / 1000.0).rounded()), locale: effectiveLocale))
                        .font(.system(size: 12, weight: GoatL10n.fontWeight(for: .medium, locale: effectiveLocale)))
                        .goatTabularDigits()
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 2)
                        .background(palette.card.color, in: Capsule())
                }
            }
        }
        .allowsHitTesting(false)
    }

    private var savedBadge: some View {
        Image(systemName: "star.fill")
            .font(.system(size: 14, weight: .regular))
            .foregroundStyle(palette.icon.color)
            .padding(4)
            .background(palette.card.color, in: Circle())
            .padding(8)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }
}

/// In-flight or failed generation tile matching RN `PendingTile` (`MobileMediaStudioScreen.tsx:375-447`).
public struct MediaStudioPendingTile: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    public let job: MediaPendingJob

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }
    public let nowMs: Int64
    public let onCancel: () -> Void
    public let onRetry: () -> Void
    public let onDismiss: () -> Void

    public init(
        job: MediaPendingJob,
        nowMs: Int64,
        onCancel: @escaping () -> Void,
        onRetry: @escaping () -> Void,
        onDismiss: @escaping () -> Void
    ) {
        self.job = job
        self.nowMs = nowMs
        self.onCancel = onCancel
        self.onRetry = onRetry
        self.onDismiss = onDismiss
    }

    public var body: some View {
        let isRunning = job.status == .running
        let ratio = CGFloat(MediaStudioLogic.aspectRatio(ratio: job.aspectRatio, width: nil, height: nil))

        ZStack {
            Color.clear.aspectRatio(ratio, contentMode: .fit)
            if isRunning { MediaStudioShimmerOverlay(isActive: true, cornerRadius: 12) }
            VStack(alignment: .leading, spacing: 8) {
                headerRow(isRunning: isRunning)
                Spacer(minLength: 4)
                footerSection(isRunning: isRunning)
            }
            .padding(12)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }
        .background(RNWorkspaceSurfaces.cardAlt(for: palette))
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private func headerRow(isRunning: Bool) -> some View {
        HStack(alignment: .center, spacing: 8) {
            Text(isRunning ? MediaL10n.generating(locale: effectiveLocale) : MediaL10n.generationFailed(locale: effectiveLocale))
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)

            Spacer(minLength: 4)

            if isRunning {
                Button(action: onCancel) {
                    Image(systemName: "xmark")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 28, height: 28)
                        .background(palette.card.color, in: Circle())
                        .frame(width: 44, height: 44)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .frame(width: 28, height: 28)
                .accessibilityLabel(MediaL10n.cancel(locale: effectiveLocale))
            }
        }
    }

    @ViewBuilder
    private func footerSection(isRunning: Bool) -> some View {
        if isRunning {
            VStack(alignment: .leading, spacing: 4) {
                Text(MediaL10n.seconds(job.elapsedSeconds(nowMs: nowMs), locale: effectiveLocale))
                    .font(.system(size: 14, weight: .semibold))
                    .goatTabularDigits()
                    .foregroundStyle(palette.foreground.color)

                Text(job.prompt)
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(2)
            }
        } else {
            VStack(alignment: .leading, spacing: 6) {
                Text(
                    MediaStudioLogic.sanitizeError(
                        job.error,
                        fallback: MediaL10n.generationFailed(locale: effectiveLocale),
                        locale: effectiveLocale
                    )
                )
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(2)

                HStack(spacing: 8) {
                    pendingActionButton(title: MediaL10n.retry(locale: effectiveLocale), action: onRetry)
                    pendingActionButton(title: MediaL10n.dismiss(locale: effectiveLocale), action: onDismiss)
                }
            }
        }
    }

    private func pendingActionButton(title: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.system(size: 12, weight: GoatL10n.fontWeight(for: .medium, locale: effectiveLocale)))
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(palette.card.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
                .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        }
        .buttonStyle(.plain)
    }
}

/// Shared subtle press-scale button style respecting system Reduce Motion.
struct MediaStudioPressScaleButtonStyle: ButtonStyle {
    let pressedScale: CGFloat

    func makeBody(configuration: Configuration) -> some View {
        PressScaleBody(configuration: configuration, pressedScale: pressedScale)
    }

    private struct PressScaleBody: View {
        @Environment(\.accessibilityReduceMotion) private var reduceMotion
        let configuration: Configuration
        let pressedScale: CGFloat

        var body: some View {
            configuration.label
                .scaleEffect(configuration.isPressed && !reduceMotion ? pressedScale : 1.0)
                .animation(
                    reduceMotion ? nil : .spring(response: 0.22, dampingFraction: 0.72),
                    value: configuration.isPressed
                )
        }
    }
}

/// Centered wrapping row layout matching RN `flex-row flex-wrap justify-center gap-2`.
struct MediaStudioCenteredWrapLayout: Layout {
    var spacing: CGFloat = 8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxWidth = proposal.width ?? .infinity
        let rows = computeRows(maxWidth: maxWidth, subviews: subviews)
        let width = rows.map(\.width).max() ?? 0
        let height = rows.reduce(CGFloat(0)) { $0 + $1.height } + CGFloat(max(0, rows.count - 1)) * spacing
        return CGSize(width: proposal.width ?? width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let rows = computeRows(maxWidth: bounds.width, subviews: subviews)
        var y = bounds.minY
        for row in rows {
            var x = bounds.minX + max(0, (bounds.width - row.width) / 2)
            for (index, size) in row.items {
                subviews[index].place(
                    at: CGPoint(x: x, y: y + (row.height - size.height) / 2),
                    proposal: ProposedViewSize(size)
                )
                x += size.width + spacing
            }
            y += row.height + spacing
        }
    }

    private struct Row {
        var items: [(Int, CGSize)] = []
        var width: CGFloat = 0
        var height: CGFloat = 0
    }

    private func computeRows(maxWidth: CGFloat, subviews: Subviews) -> [Row] {
        var rows: [Row] = []
        var current = Row()
        for (index, subview) in subviews.enumerated() {
            let size = subview.sizeThatFits(.unspecified)
            let needed = current.items.isEmpty ? size.width : current.width + spacing + size.width
            if !current.items.isEmpty && needed > maxWidth {
                rows.append(current)
                current = Row()
            }
            current.width = current.items.isEmpty ? size.width : current.width + spacing + size.width
            current.height = max(current.height, size.height)
            current.items.append((index, size))
        }
        if !current.items.isEmpty { rows.append(current) }
        return rows
    }
}
