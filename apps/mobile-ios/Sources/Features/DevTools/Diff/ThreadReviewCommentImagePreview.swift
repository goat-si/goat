import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Full-screen image preview for attached review-comment screenshots (RN `ReviewCommentComposerSheet.tsx:334,396`
/// -> `FilePreviewModal` / `FilePreviewGallery`, P9T2-01).
struct ThreadReviewCommentImagePreview: View {
    let attachments: [ThreadReviewCommentImageAttachment]
    @Binding var selectedID: String
    let onClose: () -> Void

    @Environment(\.locale) private var locale
    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    @State private var activeDragY: CGFloat = 0
    @State private var isZoomed = false

    private var currentAttachment: ThreadReviewCommentImageAttachment? {
        attachments.first { $0.id == selectedID } ?? attachments.first
    }

    private var currentIndex: Int? {
        guard let currentAttachment else { return nil }
        return attachments.firstIndex { $0.id == currentAttachment.id }
    }

    var body: some View {
        ZStack(alignment: .top) {
            Color.black
                .opacity(1 - min(abs(activeDragY) / 400, 0.6))
                .ignoresSafeArea()

            TabView(selection: $selectedID) {
                ForEach(attachments) { attachment in
                    ReviewCommentZoomableAttachmentPage(
                        attachment: attachment,
                        isSelected: attachment.id == selectedID,
                        isZoomed: $isZoomed
                    )
                    .tag(attachment.id)
                }
            }
            #if os(iOS)
            .tabViewStyle(.page(indexDisplayMode: .never))
            .scrollDisabled(isZoomed)
            #endif
            .offset(y: activeDragY)
            .mediaDismissPan(isEnabled: !isZoomed) { drag in
                switch drag {
                case .changed(let translation) where !isZoomed: activeDragY = translation
                case .ended(let translation, _) where !isZoomed && abs(translation) > 120: onClose()
                default: withAnimation(.snappy) { activeDragY = 0 }
                }
            }

            headerOverlay
        }
        .accessibilityAction(.escape) {
            onClose()
        }
        .onAppear {
            #if canImport(UIKit)
            UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
            #endif
        }
        .onChange(of: selectedID) { _, _ in
            isZoomed = false
            activeDragY = 0
        }
    }

    private var headerOverlay: some View {
        HStack(spacing: 10) {
            Text(currentAttachment?.filename ?? GoatL10n.sourceText("Image", locale: effectiveLocale))
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.white)
                .lineLimit(1)
                .truncationMode(.middle)
                .frame(maxWidth: .infinity, alignment: .leading)

            if attachments.count > 1, let currentIndex {
                Text("\(currentIndex + 1) / \(attachments.count)")
                    .font(.caption.weight(.medium))
                    .monospacedDigit()
                    .foregroundStyle(.white.opacity(0.9))
                    .padding(.horizontal, 10)
                    .padding(.vertical, 4)
                    .background(Capsule().fill(.white.opacity(0.16)))
                    .accessibilityLabel(GoatL10n.sourceText("Image \(currentIndex + 1) of \(attachments.count)", locale: effectiveLocale))
            }

            Button(action: onClose) {
                Image(systemName: "xmark")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(.white)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .background(Circle().fill(.white.opacity(0.18)))
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .accessibilityLabel(GoatL10n.sourceText("Close", locale: effectiveLocale))
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .background(
            LinearGradient(
                colors: [.black.opacity(0.72), .black.opacity(0)],
                startPoint: .top,
                endPoint: .bottom
            )
            .ignoresSafeArea(edges: .top)
        )
    }
}

private struct ReviewCommentZoomableAttachmentPage: View {
    @Environment(\.locale) private var locale
    let attachment: ThreadReviewCommentImageAttachment
    let isSelected: Bool
    @Binding var isZoomed: Bool

    @State private var gesture = ViewerGestureState()
    @GestureState private var isPinchActive = false
    @GestureState private var isPanActive = false
    @State private var decoded: DecodedImage?

    private struct DecodedImage {
        let image: Image
        let size: CGSize
    }

    init(
        attachment: ThreadReviewCommentImageAttachment,
        isSelected: Bool,
        isZoomed: Binding<Bool>
    ) {
        self.attachment = attachment
        self.isSelected = isSelected
        _isZoomed = isZoomed
        _decoded = State(initialValue: Self.decodeImage(from: attachment.data))
    }

    var body: some View {
        GeometryReader { geometry in
            Group {
                if let decoded {
                    zoomable(decoded, page: geometry.size)
                } else {
                    Text(GoatL10n.sourceText("Image unavailable", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                        .font(.subheadline)
                        .foregroundStyle(.white.opacity(0.75))
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .onChange(of: attachment.id) { _, _ in
            decoded = Self.decodeImage(from: attachment.data)
            change { $0.resetZoom() }
        }
        .onChange(of: isSelected) { _, _ in
            change { $0.resetZoom() }
        }
        // A pinch or a drag that the system takes away ends here, without its onEnded.
        .onChange(of: isPinchActive) { _, active in
            if !active { endPinch() }
        }
        .onChange(of: isPanActive) { _, active in
            if !active { gesture.endPan() }
        }
    }

    private func zoomable(_ decoded: DecodedImage, page: CGSize) -> some View {
        let fitted = ReviewCommentImageZoom.fittedSize(image: decoded.size, page: page)
        return decoded.image
            .resizable()
            .scaledToFit()
            .padding(.horizontal, ReviewCommentImageZoom.sideMargin)
            .scaleEffect(gesture.zoomScale)
            .offset(gesture.panOffset)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .contentShape(Rectangle())
            .accessibilityLabel(attachment.filename)
            // Turning the phone or resizing the window moves the edges.
            .onChange(of: page) { _, page in
                ReviewCommentImageZoom.keepEdges(&gesture, image: decoded.size, page: page)
            }
            .gesture(
                MagnifyGesture()
                    .updating($isPinchActive) { _, active, _ in active = true }
                    .onChanged { value in
                        change { $0.updatePinch(value.magnification, viewportSize: page, fittedSize: fitted) }
                    }
                    .onEnded { _ in endPinch() }
            )
            // At normal size this drag is off, so a sideways swipe turns the page and a vertical one closes.
            .simultaneousGesture(
                DragGesture(minimumDistance: 10)
                    .updating($isPanActive) { _, active, _ in active = true }
                    .onChanged { value in
                        gesture.updatePan(value.translation, viewportSize: page, fittedSize: fitted)
                    }
                    .onEnded { _ in gesture.endPan() },
                including: MediaViewerPan.imagePanMask(isZoomed: gesture.isZoomed)
            )
            .onTapGesture(count: 2) {
                withAnimation(.snappy) {
                    change { $0.setZoom(ImageLightboxPhysics.toggledDoubleTapScale(current: $0.zoomScale)) }
                }
            }
    }

    /// Changes the zoom and tells the gallery, which holds its pages still while the image on screen is zoomed.
    private func change(_ update: (inout ViewerGestureState) -> Void) {
        update(&gesture)
        if isSelected { isZoomed = gesture.isZoomed }
    }

    private func endPinch() {
        guard gesture.isPinching else { return }
        withAnimation(.snappy) { change { ReviewCommentImageZoom.endPinch(&$0) } }
    }

    private static func decodeImage(from data: Data) -> DecodedImage? {
        #if canImport(UIKit)
        return UIImage(data: data).map { DecodedImage(image: Image(uiImage: $0), size: $0.size) }
        #elseif canImport(AppKit)
        return NSImage(data: data).map { DecodedImage(image: Image(nsImage: $0), size: $0.size) }
        #else
        return nil
        #endif
    }
}

/// How an attached image lies on its page. `ViewerGestureState` keeps the zoom and the position.
enum ReviewCommentImageZoom {
    static let sideMargin: CGFloat = 8
    /// A pinch that ends below this goes back to normal size, or a barely larger image would hold the pages still.
    static let smallestZoom: CGFloat = 1.05

    /// The size of the image at 1x. The drag stops where the enlarged image ends, and never moves its empty bands.
    static func fittedSize(image: CGSize, page: CGSize) -> CGSize {
        ImageLightboxPhysics.aspectFitSize(
            imageSize: image, in: CGSize(width: max(0, page.width - 2 * sideMargin), height: page.height)
        )
    }

    static func endPinch(_ gesture: inout ViewerGestureState) {
        let dragStart = gesture.isPanning ? gesture.basePan : nil
        if gesture.endPinchNeedsReset() || gesture.zoomScale <= smallestZoom { gesture.resetZoom() }
        // A finger that stays down after the pinch reports its whole way again, so it still counts from where it began.
        if gesture.isZoomed, let dragStart { gesture.basePan = dragStart }
    }

    /// Moves a zoomed image back inside a page of another size.
    static func keepEdges(_ gesture: inout ViewerGestureState, image: CGSize, page: CGSize) {
        gesture.panOffset = ImageLightboxPhysics.clampedPanOffset(
            gesture.panOffset, zoomScale: gesture.zoomScale, viewportSize: page, fittedContentSize: fittedSize(image: image, page: page)
        )
        gesture.basePan = gesture.panOffset
    }
}

private struct ReviewCommentImagePreviewModifier: ViewModifier {
    let attachments: [ThreadReviewCommentImageAttachment]
    @Binding var selectedID: String?
    @State private var lastPresentedID: String?

    private var isPresented: Binding<Bool> {
        Binding(
            get: {
                guard let id = selectedID else { return false }
                return attachments.contains { $0.id == id }
            },
            set: { presented in
                if !presented {
                    selectedID = nil
                }
            }
        )
    }

    private var activeID: Binding<String> {
        Binding(
            get: {
                if let selectedID, attachments.contains(where: { $0.id == selectedID }) {
                    return selectedID
                }
                if let lastPresentedID, attachments.contains(where: { $0.id == lastPresentedID }) {
                    return lastPresentedID
                }
                return attachments.first?.id ?? ""
            },
            set: { next in
                guard selectedID != nil,
                      attachments.contains(where: { $0.id == next }) else {
                    return
                }
                lastPresentedID = next
                selectedID = next
            }
        )
    }

    func body(content: Content) -> some View {
        let base = content.onChange(of: selectedID) { _, newValue in
            if let newValue, attachments.contains(where: { $0.id == newValue }) {
                lastPresentedID = newValue
            }
        }
        #if os(iOS)
        base.fullScreenCover(isPresented: isPresented) {
            ThreadReviewCommentImagePreview(
                attachments: attachments,
                selectedID: activeID,
                onClose: { selectedID = nil }
            )
        }
        #else
        base.sheet(isPresented: isPresented) {
            ThreadReviewCommentImagePreview(
                attachments: attachments,
                selectedID: activeID,
                onClose: { selectedID = nil }
            )
            .frame(minWidth: 520, minHeight: 420)
        }
        #endif
    }
}

extension View {
    /// Presents the review-comment image preview full-screen on iOS and as a sheet on macOS.
    func reviewCommentImagePreview(
        attachments: [ThreadReviewCommentImageAttachment],
        selectedID: Binding<String?>
    ) -> some View {
        modifier(ReviewCommentImagePreviewModifier(attachments: attachments, selectedID: selectedID))
    }
}
