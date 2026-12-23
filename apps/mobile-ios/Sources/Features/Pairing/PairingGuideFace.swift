import SwiftUI

/// GOAT's face on the first connection screen (docs/design/2026-12-23-bot-face-3d-prd.md 3.6). It wakes up once, looks at
/// the camera or the code while the person uses them, waits half-asleep while the phone connects, and hops and spins when
/// the first computer is paired. No button waits for it.
struct PairingGuideFace: View {
    /// The usual size, and the one for smaller screens.
    static let sizes: [CGFloat] = [96, 72]

    /// The space above the face. A jump goes a little higher and ends below the title.
    static func top(of size: CGFloat) -> CGFloat { size / 12 }

    /// How large the face can be with the ways to sign in and the whole scan card still on the screen below it. "Paste pairing
    /// link" may be cut at the edge, which also shows that the page goes on.
    struct Room {
        var screen: CGFloat = 0
        /// Where the scan card ends on the page without the face.
        private(set) var card: CGFloat = 0
        private var width: CGFloat = 0
        private var text: DynamicTypeSize?
        private var isOfTheStart = false

        /// Once the face is decided, only another page width or text size is news, also while the person scans or pairs. A sign-in
        /// that makes its card taller is not, so nothing jumps meanwhile. A size decided next to a sign-in is decided again when
        /// that is over.
        mutating func measure(cardEnd: CGFloat, width: CGFloat, text: DynamicTypeSize, isStart: Bool, isDecided: Bool) {
            guard width != self.width || text != self.text || isStart && !(isDecided && isOfTheStart) else { return }
            card = cardEnd
            self.width = width
            self.text = text
            isOfTheStart = isStart
        }

        /// Nil when no size fits.
        var face: CGFloat? {
            guard card > 0, text?.isAccessibilitySize != true else { return nil }
            return PairingGuideFace.sizes.first { card + $0 + PairingGuideFace.top(of: $0) <= screen }
        }
    }

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let viewModel: PairingViewModel
    let size: CGFloat
    @State private var isAwake = false
    @State private var isCelebrating = false
    @State private var cues = BotFaceCues()

    var body: some View {
        let isLooking = Self.looksDown(viewModel)
        BotDrawnFace(
            drawing: .goat(), size: size, seed: "goat", request: .init(state: state, place: .sheet), cues: cues, isTouchable: true
        )
        .frame(maxWidth: .infinity)
        .padding(.top, Self.top(of: size))
        .task {
            try? await Task.sleep(for: .milliseconds(800))
            isAwake = true
        }
        .onChange(of: isLooking) { _, looks in
            cues.send(.look(x: 0, y: -1, milliseconds: looks ? 10 * 60_000 : 0))
        }
        .onChange(of: viewModel.penError) { _, error in if error != nil { cues.send(.nod) } }
        .task(id: Self.isPaired(viewModel)) {
            guard Self.isPaired(viewModel) else { return }
            isCelebrating = true
            try? await Task.sleep(for: .seconds(4))
            isCelebrating = false
        }
    }

    private var state: BotFaceMotionState {
        Self.state(viewModel, isAwake: isAwake || reduceMotion, isCelebrating: isCelebrating)
    }

    static func state(_ viewModel: PairingViewModel, isAwake: Bool, isCelebrating: Bool) -> BotFaceMotionState {
        if isCelebrating { return .finished }
        if viewModel.penPairingActive, !looksDown(viewModel) { return .connecting }
        return isAwake ? .idle : .sleeping
    }

    /// The camera, the code to compare and the field for a link are below the face.
    static func looksDown(_ viewModel: PairingViewModel) -> Bool {
        if isPaired(viewModel) { return false }
        if case .code = viewModel.penView { return true }
        return viewModel.isCameraActive || viewModel.advancedExpanded && !viewModel.penPairingActive
    }

    static func isPaired(_ viewModel: PairingViewModel) -> Bool {
        if case .paired = viewModel.penView { return true }
        return false
    }
}
