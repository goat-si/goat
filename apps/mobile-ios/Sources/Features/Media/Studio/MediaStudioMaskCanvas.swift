import CoreGraphics
import Foundation
import ImageIO
import Observation
import SwiftUI
import UniformTypeIdentifiers

/// Active tool on the Media Studio inpainting mask canvas (`U-P1-9`).
public enum MediaMaskTool: String, CaseIterable, Identifiable, Sendable, Equatable {
    case brush
    case eraser

    public var id: String { rawValue }
}

/// Brush preset matching Web `MediaMaskPainter.tsx:12-16` (`24`, `48`, `96` at 1024px reference).
public enum MediaMaskBrushSize: Int, CaseIterable, Identifiable, Sendable, Equatable {
    case small = 24
    case medium = 48
    case large = 96

    public var id: Int { rawValue }

    /// Width normalized against a 1024px reference edge so strokes stay consistent across viewports.
    public var normalizedWidth: CGFloat {
        CGFloat(rawValue) / 1024.0
    }

    public func shortLabel(locale: Locale) -> String {
        switch self {
        case .small: return GoatL10n.sourceText("S", locale: locale)
        case .medium: return GoatL10n.sourceText("M", locale: locale)
        case .large: return GoatL10n.sourceText("L", locale: locale)
        }
    }

    public func accessibilityLabel(locale: Locale) -> String {
        switch self {
        case .small: return GoatL10n.sourceText("Small brush", locale: locale)
        case .medium: return GoatL10n.sourceText("Medium brush", locale: locale)
        case .large: return GoatL10n.sourceText("Large brush", locale: locale)
        }
    }
}

/// Resolution-independent mask stroke stored in normalized `[0, 1]` image coordinates.
public struct MediaMaskStroke: Equatable, Sendable {
    public let tool: MediaMaskTool
    public let normalizedWidth: CGFloat
    public var points: [CGPoint]

    public init(tool: MediaMaskTool, normalizedWidth: CGFloat, points: [CGPoint]) {
        self.tool = tool
        self.normalizedWidth = max(0.004, min(0.5, normalizedWidth))
        self.points = points
    }
}

/// Observable state and RGBA PNG exporter for the Media Studio inpainting mask canvas (`U-P1-9`).
/// Matches Web `MediaMaskPainter.tsx:72-86`: exported PNG fills opaque black (`rgba(0,0,0,255)`)
/// for preserved pixels and punches transparent (`alpha == 0`) editable regions for `.brush` strokes,
/// while `.eraser` strokes restore opaque black.
@Observable
@MainActor
public final class MediaMaskCanvasModel {
    public var tool: MediaMaskTool = .brush
    public var brushSize: MediaMaskBrushSize = .medium
    public private(set) var strokes: [MediaMaskStroke] = []
    public private(set) var activeStroke: MediaMaskStroke?
    public private(set) var undoneStrokes: [MediaMaskStroke] = []

    public init() {}

    public var allStrokes: [MediaMaskStroke] {
        if let activeStroke {
            return strokes + [activeStroke]
        }
        return strokes
    }

    public var canUndo: Bool { !strokes.isEmpty }
    public var canRedo: Bool { !undoneStrokes.isEmpty }
    public var canClear: Bool { !strokes.isEmpty || activeStroke != nil }
    public var hasPaintedMask: Bool {
        allStrokes.contains { $0.tool == .brush && !$0.points.isEmpty }
    }

    public func beginStroke(at normalizedPoint: CGPoint) {
        let clamped = Self.clamp(normalizedPoint)
        activeStroke = MediaMaskStroke(
            tool: tool,
            normalizedWidth: brushSize.normalizedWidth,
            points: [clamped]
        )
    }

    public func appendPoint(_ normalizedPoint: CGPoint) {
        let clamped = Self.clamp(normalizedPoint)
        guard var current = activeStroke else {
            beginStroke(at: clamped)
            return
        }
        if let last = current.points.last {
            let dx = clamped.x - last.x
            let dy = clamped.y - last.y
            if (dx * dx + dy * dy) < 0.000004 { return }
        }
        current.points.append(clamped)
        activeStroke = current
    }

    public func endStroke() {
        guard let finished = activeStroke else { return }
        activeStroke = nil
        guard !finished.points.isEmpty else { return }
        strokes.append(finished)
        undoneStrokes.removeAll()
    }

    public func undo() {
        guard let popped = strokes.popLast() else { return }
        undoneStrokes.append(popped)
    }

    public func redo() {
        guard let restored = undoneStrokes.popLast() else { return }
        strokes.append(restored)
    }

    public func clear() {
        activeStroke = nil
        strokes.removeAll()
        undoneStrokes.removeAll()
    }

    /// Exports an RGBA PNG mask at `pixelSize` where brushed regions are transparent (`alpha == 0`)
    /// and unbrushed/erased regions are opaque black (`rgba(0,0,0,255)`).
    public func exportMaskPNG(pixelSize: CGSize) -> Data? {
        Self.renderMaskPNG(strokes: allStrokes, pixelSize: pixelSize)
    }

    public nonisolated static func renderMaskPNG(
        strokes: [MediaMaskStroke],
        pixelSize: CGSize
    ) -> Data? {
        let width = max(1, min(4096, Int(saturating: pixelSize.width.rounded())))
        let height = max(1, min(4096, Int(saturating: pixelSize.height.rounded())))
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        let bitmapInfo = CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue)
        guard let ctx = CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: colorSpace,
            bitmapInfo: bitmapInfo.rawValue
        ) else {
            return nil
        }

        let w = CGFloat(width)
        let h = CGFloat(height)
        let refEdge = max(w, h)

        // Opaque black base = preserved area.
        ctx.setBlendMode(.copy)
        ctx.setFillColor(red: 0, green: 0, blue: 0, alpha: 1)
        ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))

        ctx.setLineCap(.round)
        ctx.setLineJoin(.round)

        for stroke in strokes where !stroke.points.isEmpty {
            let lineWidth = max(1, stroke.normalizedWidth * refEdge)
            ctx.setLineWidth(lineWidth)
            switch stroke.tool {
            case .brush:
                // Editable area: transparent hole (Web `destination-out` parity).
                ctx.setBlendMode(.clear)
                ctx.setStrokeColor(red: 0, green: 0, blue: 0, alpha: 0)
            case .eraser:
                // Restore preserved opaque black area.
                ctx.setBlendMode(.normal)
                ctx.setStrokeColor(red: 0, green: 0, blue: 0, alpha: 1)
            }
            ctx.beginPath()
            let first = stroke.points[0]
            let startX = first.x * w
            let startY = (1.0 - first.y) * h
            ctx.move(to: CGPoint(x: startX, y: startY))
            if stroke.points.count == 1 {
                ctx.addLine(to: CGPoint(x: startX + 0.01, y: startY))
            } else {
                for pt in stroke.points.dropFirst() {
                    ctx.addLine(to: CGPoint(x: pt.x * w, y: (1.0 - pt.y) * h))
                }
            }
            ctx.strokePath()
        }

        guard let cgImage = ctx.makeImage() else { return nil }
        let out = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(out, UTType.png.identifier as CFString, 1, nil) else {
            return nil
        }
        CGImageDestinationAddImage(dest, cgImage, nil)
        guard CGImageDestinationFinalize(dest), out.length > 0 else { return nil }
        return out as Data
    }

    private static func clamp(_ point: CGPoint) -> CGPoint {
        CGPoint(
            x: min(1, max(0, point.x.isFinite ? point.x : 0)),
            y: min(1, max(0, point.y.isFinite ? point.y : 0))
        )
    }
}

/// Interactive inpainting mask editor sheet for Media Studio (`U-P1-9`, EN/KO, Dynamic Type).
public struct MediaStudioMaskCanvasSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @ScaledMetric(relativeTo: .body) private var toolButtonSize: CGFloat = 44

    @Bindable private var viewModel: MediaStudioViewModel
    @State private var canvasModel = MediaMaskCanvasModel()
    @State private var resolvedURLPixelSize: CGSize?
    @State private var isExporting = false
    @State private var exportError: String?
    @State private var asksToDiscard = false
    /// Where the finger went down that the upload does not know about. Its stroke stays out when the upload fails, too.
    @State private var ignoredStart: CGPoint?
    public let reference: MediaStudioReference
    public let onClose: () -> Void

    public init(
        viewModel: MediaStudioViewModel,
        reference: MediaStudioReference,
        onClose: @escaping () -> Void
    ) {
        self._viewModel = Bindable(viewModel)
        self.reference = reference
        self.onClose = onClose
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var libraryItem: MediaLibraryItem? {
        reference.itemId.flatMap { viewModel.item(withId: $0) }
    }

    private var sourcePixelSize: CGSize {
        Self.resolveSourcePixelSize(
            reference: reference,
            libraryItem: libraryItem,
            resolvedURLSize: resolvedURLPixelSize
        )
    }

    /// Resolves exact natural pixel dimensions for `reference` across inline preview bytes,
    /// resolved file URL metadata, and Library item dimensions/aspect ratio (`U-P1-9`).
    public static func resolveSourcePixelSize(
        reference: MediaStudioReference,
        libraryItem: MediaLibraryItem?,
        resolvedURLSize: CGSize? = nil
    ) -> CGSize {
        if let resolvedURLSize, resolvedURLSize.width > 0, resolvedURLSize.height > 0 {
            return resolvedURLSize
        }
        if let data = reference.previewImageData,
           let size = GoatImageCache.imagePixelSize(in: data),
           size.width > 0, size.height > 0 {
            return size
        }
        if let item = libraryItem {
            if let w = item.width, let h = item.height, w > 0, h > 0 {
                return CGSize(width: w, height: h)
            }
            if let ratioStr = item.aspectRatio, !ratioStr.isEmpty {
                let ratio = MediaStudioLogic.aspectRatio(ratio: ratioStr, width: nil, height: nil)
                if ratio >= 1 {
                    return CGSize(width: 1024, height: max(1, (1024.0 / ratio).rounded()))
                } else {
                    return CGSize(width: max(1, (1024.0 * ratio).rounded()), height: 1024)
                }
            }
        }
        return CGSize(width: 1024, height: 1024)
    }

    public var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                Text(
                    GoatL10n.sourceText("Paint over the area you want to edit. Painted strokes become the editable mask.", locale: effectiveLocale)
                )
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 16)
                .padding(.vertical, 10)

                canvasStage
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .padding(.horizontal, 16)

                if let exportError {
                    Text(exportError)
                        .font(.footnote)
                        .foregroundStyle(palette.danger.color)
                        .padding(.horizontal, 16)
                        .padding(.top, 8)
                }

                toolbarSection
            }
            .background(palette.screen.color.ignoresSafeArea())
            .modifier(AIDataConsentPrompt(scope: viewModel.aiDataMaskScope))
            .navigationTitle(GoatL10n.sourceText("Inpaint mask", locale: effectiveLocale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(MediaL10n.cancel(locale: effectiveLocale)) { if canvasModel.hasPaintedMask { asksToDiscard = true } else { onClose() } }
                        .disabled(isExporting)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(MediaL10n.done(locale: effectiveLocale)) {
                        Task { await commitMask() }
                    }
                    .disabled(isExporting || !canvasModel.hasPaintedMask)
                }
            }
            .task(id: reference.previewUrl) {
                await loadRemotePixelSizeIfNeeded()
            }
        }
        .goatKeepsUnsavedText(canvasModel.hasPaintedMask, isBusy: isExporting, asksToDiscard: $asksToDiscard, onDiscard: onClose)
    }

    private func loadRemotePixelSizeIfNeeded() async {
        guard reference.previewImageData == nil else { return }
        if let item = libraryItem, let w = item.width, let h = item.height, w > 0, h > 0 {
            return
        }
        guard let rawPath = reference.previewUrl?.trimmingCharacters(in: .whitespacesAndNewlines),
              !rawPath.isEmpty else { return }
        let resolvedURL: URL?
        if rawPath.hasPrefix("/") {
            resolvedURL = await viewModel.resolveFileURL(path: rawPath)
        } else {
            resolvedURL = MediaStudioPlatformImage.validURL(from: rawPath)
        }
        guard let resolvedURL, resolvedURL.isFileURL else { return }
        let measured: CGSize? = await Task.detached(priority: .utility) {
            guard let source = CGImageSourceCreateWithURL(resolvedURL as CFURL, nil),
                  let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
                  let w = props[kCGImagePropertyPixelWidth] as? CGFloat,
                  let h = props[kCGImagePropertyPixelHeight] as? CGFloat,
                  w > 0, h > 0
            else { return nil }
            let orientation = (props[kCGImagePropertyOrientation] as? UInt32)
                ?? (props[kCGImagePropertyOrientation] as? Int).map(UInt32.init)
                ?? 1
            if (5...8).contains(orientation) {
                return CGSize(width: h, height: w)
            }
            return CGSize(width: w, height: h)
        }.value
        guard !Task.isCancelled, let measured else { return }
        resolvedURLPixelSize = measured
    }

    private var canvasStage: some View {
        GeometryReader { geometry in
            let fitted = ImageLightboxPhysics.aspectFitSize(
                imageSize: sourcePixelSize,
                in: geometry.size
            )
            let safeSize = CGSize(
                width: max(1, fitted.width),
                height: max(1, fitted.height)
            )
            ZStack {
                MediaStudioPlatformImage(
                    imageData: reference.previewImageData,
                    urlString: reference.previewUrl,
                    contentMode: .fit,
                    urlGeneration: viewModel.mediaURLGeneration,
                    maxPixelDimension: 1440,
                    resolveURL: { path in await viewModel.resolveFileURL(path: path) }
                )
                .frame(width: safeSize.width, height: safeSize.height)
                .allowsHitTesting(false)

                Canvas { context, size in
                    let refEdge = max(size.width, size.height)
                    context.drawLayer { layer in
                        for stroke in canvasModel.allStrokes where !stroke.points.isEmpty {
                            var path = Path()
                            let first = CGPoint(
                                x: stroke.points[0].x * size.width,
                                y: stroke.points[0].y * size.height
                            )
                            path.move(to: first)
                            if stroke.points.count == 1 {
                                path.addLine(to: CGPoint(x: first.x + 0.5, y: first.y))
                            } else {
                                for pt in stroke.points.dropFirst() {
                                    path.addLine(to: CGPoint(x: pt.x * size.width, y: pt.y * size.height))
                                }
                            }
                            let style = StrokeStyle(
                                lineWidth: max(2, stroke.normalizedWidth * refEdge),
                                lineCap: .round,
                                lineJoin: .round
                            )
                            switch stroke.tool {
                            case .brush:
                                layer.blendMode = .normal
                                layer.stroke(path, with: .color(Color.white.opacity(0.55)), style: style)
                            case .eraser:
                                layer.blendMode = .clear
                                layer.stroke(path, with: .color(Color.black), style: style)
                            }
                        }
                    }
                }
                .frame(width: safeSize.width, height: safeSize.height)
                .contentShape(Rectangle())
                .gesture(
                    DragGesture(minimumDistance: 0)
                        .onChanged { value in
                            // The upload has the strokes of when Done was tapped.
                            if isExporting { ignoredStart = value.startLocation }
                            guard ignoredStart != value.startLocation else { return }
                            let normalized = CGPoint(
                                x: value.location.x / safeSize.width,
                                y: value.location.y / safeSize.height
                            )
                            if canvasModel.activeStroke == nil {
                                canvasModel.beginStroke(at: normalized)
                            } else {
                                canvasModel.appendPoint(normalized)
                            }
                        }
                        .onEnded { _ in
                            ignoredStart = nil
                            canvasModel.endStroke()
                        }
                )
            }
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private var toolbarSection: some View {
        VStack(spacing: 10) {
            HStack(spacing: 8) {
                toolPill(
                    tool: .brush,
                    icon: "paintbrush.pointed",
                    label: GoatL10n.sourceText("Brush", locale: effectiveLocale)
                )
                toolPill(
                    tool: .eraser,
                    icon: "eraser",
                    label: GoatL10n.sourceText("Eraser", locale: effectiveLocale)
                )
                Spacer(minLength: 4)
                iconActionButton(
                    icon: "arrow.uturn.backward",
                    label: GoatL10n.sourceText("Undo", locale: effectiveLocale),
                    disabled: !canvasModel.canUndo || isExporting
                ) {
                    canvasModel.undo()
                }
                iconActionButton(
                    icon: "trash",
                    label: GoatL10n.sourceText("Clear", locale: effectiveLocale),
                    disabled: !canvasModel.canClear || isExporting
                ) {
                    canvasModel.clear()
                }
            }

            HStack(spacing: 8) {
                ForEach(MediaMaskBrushSize.allCases) { preset in
                    let selected = canvasModel.brushSize == preset
                    Button {
                        canvasModel.brushSize = preset
                    } label: {
                        Text(preset.shortLabel(locale: effectiveLocale))
                            .font(.footnote.weight(GoatL10n.fontWeight(for: selected ? .semibold : .medium, locale: effectiveLocale)))
                            .foregroundStyle(selected ? palette.primaryForeground.color : palette.foreground.color)
                            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(
                                selected ? palette.primary.color : palette.card.color,
                                in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                            )
                            .overlay(
                                RoundedRectangle(cornerRadius: 10, style: .continuous)
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                            )
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(preset.accessibilityLabel(locale: effectiveLocale))
                    .accessibilityAddTraits(selected ? .isSelected : [])
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .background(palette.card.color)
        .overlay(alignment: .top) {
            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)
        }
    }

    private func toolPill(tool: MediaMaskTool, icon: String, label: String) -> some View {
        let selected = canvasModel.tool == tool
        return Button {
            canvasModel.tool = tool
        } label: {
            Label(label, systemImage: icon)
                .font(.footnote.weight(GoatL10n.fontWeight(for: selected ? .semibold : .medium, locale: effectiveLocale)))
                .foregroundStyle(selected ? palette.primaryForeground.color : palette.foreground.color)
                .padding(.horizontal, 12)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(
                    selected ? palette.primary.color : palette.groupedCard.color,
                    in: Capsule()
                )
                .overlay(
                    Capsule()
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func iconActionButton(
        icon: String,
        label: String,
        disabled: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: icon)
                .font(.body.weight(.medium))
                .foregroundStyle(palette.icon.color)
                .frame(width: max(GoatTokens.Layout.minTouchTarget, toolButtonSize), height: max(GoatTokens.Layout.minTouchTarget, toolButtonSize))
                .background(palette.groupedCard.color, in: Circle())
                .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .opacity(disabled ? 0.4 : 1.0)
        .accessibilityLabel(label)
    }

    private func commitMask() async {
        guard !isExporting else { return }
        isExporting = true
        exportError = nil
        defer { isExporting = false }

        let strokes = canvasModel.allStrokes
        let pixelSize = sourcePixelSize
        let pngData = await Task.detached(priority: .userInitiated) {
            MediaMaskCanvasModel.renderMaskPNG(strokes: strokes, pixelSize: pixelSize)
        }.value

        guard let pngData, !pngData.isEmpty else {
            exportError = GoatL10n.sourceText("Could not export mask image.", locale: effectiveLocale)
            return
        }
        let ok = await viewModel.applyMaskPNG(pngData)
        if ok {
            onClose()
        } else if !AIDataConsentGate.shared.needsQuestion(viewModel.aiDataRecipient) {
            exportError = GoatL10n.sourceText("Could not upload mask. Please try again.", locale: effectiveLocale)
        }
    }
}
