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

    @GestureState private var activeDragY: CGFloat = 0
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
            #endif
            .offset(y: activeDragY)
            .animation(.snappy, value: activeDragY == 0)
            .simultaneousGesture(
                DragGesture(minimumDistance: 20)
                    .updating($activeDragY) { value, state, _ in
                        guard !isZoomed, abs(value.translation.height) > abs(value.translation.width) else {
                            return
                        }
                        state = value.translation.height
                    }
                    .onEnded { value in
                        let isVertical = abs(value.translation.height) > abs(value.translation.width)
                        if !isZoomed, isVertical, abs(value.translation.height) > 120 {
                            onClose()
                        }
                    }
            )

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
        }
    }

    private var headerOverlay: some View {
        HStack(spacing: 10) {
            Text(currentAttachment?.filename ?? "Image")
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
                    .accessibilityLabel("Image \(currentIndex + 1) of \(attachments.count)")
            }

            Button(action: onClose) {
                Image(systemName: "xmark")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(.white)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .background(Circle().fill(.white.opacity(0.18)))
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .accessibilityLabel("Close")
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
    let attachment: ThreadReviewCommentImageAttachment
    let isSelected: Bool
    @Binding var isZoomed: Bool

    @State private var baseScale: CGFloat = 1
    @GestureState private var pinchScale: CGFloat = 1
    @State private var decodedImage: Image?

    init(
        attachment: ThreadReviewCommentImageAttachment,
        isSelected: Bool,
        isZoomed: Binding<Bool>
    ) {
        self.attachment = attachment
        self.isSelected = isSelected
        _isZoomed = isZoomed
        _decodedImage = State(initialValue: Self.decodeImage(from: attachment.data))
    }

    private var effectiveScale: CGFloat {
        min(max(baseScale * pinchScale, 1), 4)
    }

    var body: some View {
        Group {
            if let decodedImage {
                decodedImage
                    .resizable()
                    .scaledToFit()
                    .scaleEffect(effectiveScale)
                    .accessibilityLabel(attachment.filename)
                    .gesture(
                        MagnifyGesture()
                            .updating($pinchScale) { value, state, _ in
                                state = value.magnification
                            }
                            .onChanged { value in
                                let next = min(max(baseScale * value.magnification, 1), 4)
                                isZoomed = next > 1.05
                            }
                            .onEnded { value in
                                baseScale = min(max(baseScale * value.magnification, 1), 4)
                                isZoomed = baseScale > 1.05
                            }
                    )
                    .onTapGesture(count: 2) {
                        withAnimation(.snappy) {
                            if baseScale > 1.05 {
                                baseScale = 1
                                isZoomed = false
                            } else {
                                baseScale = 2.5
                                isZoomed = true
                            }
                        }
                    }
            } else {
                Text("Image unavailable")
                    .font(.subheadline)
                    .foregroundStyle(.white.opacity(0.75))
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(.horizontal, 8)
        .onChange(of: attachment.id) { _, _ in
            decodedImage = Self.decodeImage(from: attachment.data)
            baseScale = 1
        }
        .onChange(of: isSelected) { _, selected in
            if !selected {
                baseScale = 1
            } else {
                isZoomed = baseScale > 1.05
            }
        }
        .onChange(of: pinchScale) { _, currentPinch in
            if currentPinch == 1, isSelected {
                isZoomed = baseScale > 1.05
            }
        }
    }

    private static func decodeImage(from data: Data) -> Image? {
        #if canImport(UIKit)
        return UIImage(data: data).map { Image(uiImage: $0) }
        #elseif canImport(AppKit)
        return NSImage(data: data).map { Image(nsImage: $0) }
        #else
        return nil
        #endif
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
