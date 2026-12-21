import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// RN `GoatImageViewerController.swift:10-12,122-181,525-535`: zoom, pan and swipe to close.
struct FullScreenFileImage: View {
    let state: FileScreenViewModel.State
    let close: () -> Void
    let retry: () -> Void
    @State private var scale: CGFloat = 1
    @State private var offset: CGSize = .zero
    @GestureState private var magnification: CGFloat = 1
    @GestureState private var translation: CGSize = .zero

    var body: some View {
        ZStack(alignment: .topTrailing) {
            Color.black.ignoresSafeArea()
            Group {
                switch state {
                case .loading: ProgressView("Preparing image preview…").tint(.white)
                case .image(let data): image(data)
                case .failed(let message): failure(message)
                default: failure("The image could not be rendered.")
                }
            }.foregroundStyle(.white).frame(maxWidth: .infinity, maxHeight: .infinity)
            Button(action: close) { Image(systemName: "xmark.circle.fill").font(.title).padding() }
                .foregroundStyle(.white).accessibilityLabel("Close preview")
        }
    }

    @ViewBuilder private func image(_ data: Data) -> some View {
        #if canImport(UIKit)
        if let image = UIImage(data: data) { zoomable(Image(uiImage: image)) }
        else { failure("The image could not be rendered.") }
        #elseif canImport(AppKit)
        if let image = NSImage(data: data) { zoomable(Image(nsImage: image)) }
        else { failure("The image could not be rendered.") }
        #endif
    }

    private func zoomable(_ image: Image) -> some View {
        image.resizable().scaledToFit()
            .scaleEffect(max(1, min(5, scale * magnification)))
            .offset(x: offset.width + translation.width, y: offset.height + translation.height)
            .gesture(MagnificationGesture().updating($magnification) { value, state, _ in state = value }
                .onEnded { value in
                    scale = max(1, min(5, scale * value))
                    if scale == 1 { offset = .zero }
                })
            .simultaneousGesture(DragGesture().updating($translation) { value, state, _ in state = value.translation }
                .onEnded { value in
                    if scale <= 1 {
                        if abs(value.translation.height) > 100 { close() }
                        offset = .zero
                    } else {
                        offset.width += value.translation.width
                        offset.height += value.translation.height
                    }
                })
            .onTapGesture(count: 2) { scale = scale > 1 ? 1 : 2; offset = .zero }
    }

    private func failure(_ message: String) -> some View {
        VStack(spacing: 12) {
            Text("Image unavailable").font(.headline)
            Text(message)
            Button("Retry image", action: retry)
        }.padding()
    }
}
