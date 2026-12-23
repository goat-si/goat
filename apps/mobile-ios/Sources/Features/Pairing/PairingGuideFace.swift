import SwiftUI

/// GOAT's face on the first connection screen (docs/design/2026-12-23-bot-face-3d-prd.md 3.6). It wakes up once, looks at
/// the camera or the code while the person uses them, waits half-asleep while the phone connects, and hops and spins when
/// the first computer is paired. No button waits for it.
struct PairingGuideFace: View {
    static let size: CGFloat = 96
    /// The face with the room a jump needs above it.
    static let height: CGFloat = size + 16

    /// Whether the ways to pair still fit on the screen below the face. Small screens and large text leave it no place.
    struct Room {
        var screen: CGFloat = 0
        /// Where the ways to pair end on the page without the face.
        var controls: CGFloat = 0
        var fits: Bool { controls > 0 && controls + PairingGuideFace.height <= screen }
    }

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let viewModel: PairingViewModel
    @State private var isAwake = false
    @State private var isCelebrating = false
    @State private var cues = BotFaceCues()

    var body: some View {
        let isLooking = Self.looksDown(viewModel)
        BotDrawnFace(
            drawing: .goat(), size: Self.size, seed: "goat", request: .init(state: state, place: .sheet), cues: cues, isTouchable: true
        )
        .frame(maxWidth: .infinity)
        .padding(.top, 16)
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
