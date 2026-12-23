import CoreGraphics
import SwiftUI

/// The live picture of the remote tab. Touch maps to clicks and wheel steps through
/// RemoteBrowserGestureInterpreter; the view model decides whether anything is sent.
public struct RemoteBrowserViewportView: View {
    @Environment(\.goatPalette) private var palette

    public let image: CGImage?
    public let frameWidth: Int
    public let frameHeight: Int
    public let agentCursor: RemoteBrowserNormalizedPoint?
    public let isInteractive: Bool
    /// Changing this forgets a touch in progress (tab switch, stop, curtain, lease change).
    public let interactionEpoch: Int
    public let onIntent: (RemoteBrowserGestureIntent, CGSize) -> Bool
    /// VoiceOver's name of the picture.
    public let pageLabel: String

    @State private var interpreter = RemoteBrowserGestureInterpreter()
    @State private var touchActive = false

    public init(
        image: CGImage?,
        frameWidth: Int,
        frameHeight: Int,
        agentCursor: RemoteBrowserNormalizedPoint?,
        isInteractive: Bool,
        interactionEpoch: Int,
        pageLabel: String = RemoteBrowserSurface.browser.title,
        onIntent: @escaping (RemoteBrowserGestureIntent, CGSize) -> Bool
    ) {
        self.image = image
        self.frameWidth = frameWidth
        self.frameHeight = frameHeight
        self.agentCursor = agentCursor
        self.isInteractive = isInteractive
        self.interactionEpoch = interactionEpoch
        self.pageLabel = pageLabel
        self.onIntent = onIntent
    }

    public var body: some View {
        GeometryReader { proxy in
            ZStack(alignment: .topLeading) {
                if let image {
                    Image(decorative: image, scale: 1)
                        .resizable()
                        .interpolation(.medium)
                        .aspectRatio(contentMode: .fit)
                        .frame(width: proxy.size.width, height: proxy.size.height)
                        .accessibilityHidden(true)
                }
                if let agentCursor, let position = RemoteBrowserCoordinateMapper.overlayPosition(
                    agentCursor,
                    containerWidth: Double(proxy.size.width),
                    containerHeight: Double(proxy.size.height),
                    frameWidth: Double(frameWidth),
                    frameHeight: Double(frameHeight)
                ) {
                    // Pointer colors (black arrow, white edge) so the cursor reads on the remote page in both
                    // app themes; the page itself is never themed by the app.
                    Image(systemName: "cursorarrow")
                        .font(.system(size: 16, weight: .regular))
                        .foregroundStyle(.black)
                        .shadow(color: .white, radius: 0.8)
                        .shadow(color: .white, radius: 0.8)
                        .position(x: position.x + 5, y: position.y + 8)
                        .allowsHitTesting(false)
                        .accessibilityLabel(RemoteBrowserL10n.string(.agentCursor))
                }
                // A stable touch layer: a new frame redraws the image underneath without cancelling the drag.
                Color.clear
                    .contentShape(Rectangle())
                    .gesture(touchGesture(size: proxy.size), including: isInteractive ? .all : .none)
                    .accessibilityElement()
                    .accessibilityLabel(pageLabel)
                    .accessibilityAddTraits(isInteractive ? .allowsDirectInteraction : [])
                    .accessibilityAction {
                        guard isInteractive else { return }
                        _ = onIntent(
                            .click(x: Double(proxy.size.width) / 2, y: Double(proxy.size.height) / 2, clickCount: 1),
                            proxy.size
                        )
                    }
            }
        }
        .onChange(of: interactionEpoch) { _, _ in resetTouch() }
        .onChange(of: isInteractive) { _, interactive in
            if !interactive { resetTouch() }
        }
        .onDisappear { resetTouch() }
    }

    private func touchGesture(size: CGSize) -> some Gesture {
        DragGesture(minimumDistance: 0, coordinateSpace: .local)
            .onChanged { value in
                let time = value.time.timeIntervalSinceReferenceDate
                if !touchActive {
                    touchActive = true
                    deliver(interpreter.began(at: value.startLocation, time: time), size: size)
                }
                deliver(interpreter.changed(to: value.location, time: time), size: size)
            }
            .onEnded { value in
                guard touchActive else { return }
                touchActive = false
                deliver(interpreter.ended(at: value.location, time: value.time.timeIntervalSinceReferenceDate), size: size)
            }
    }

    private func deliver(_ intents: [RemoteBrowserGestureIntent], size: CGSize) {
        for intent in intents {
            _ = onIntent(intent, size)
        }
    }

    private func resetTouch() {
        interpreter.cancel()
        touchActive = false
    }
}
