import SwiftUI

/// Something a person does that a face answers.
enum BotFaceCue: Equatable {
    case tap
    case dragStart
    case drag(by: CGSize, milliseconds: Double)
    case dragEnd
    /// Looks at a point, -1 to 1 from the middle of the face with y up, for a while.
    case look(x: Double, y: Double, milliseconds: Double)
    case nod
}

/// The way from a screen to its large face. Cues for a face that does not move are lost, except in the moment between
/// a touch and the face it starts.
@MainActor
final class BotFaceCues {
    #if canImport(UIKit) && canImport(GoatClientCore)
    private weak var view: BotFaceMotionUIView?
    #endif
    private var early: [BotFaceCue] = []
    private var isStarting = false

    init() {}

    /// A message was sent. The large face of an empty chat gives way to the first message, so the face that is there a
    /// moment later nods.
    func messageSent() {
        #if canImport(UIKit) && canImport(GoatClientCore)
        // A sleeping face wakes up when the bot starts to read, and a nod would cut that short.
        if view?.state == .sleeping { return }
        #endif
        Task {
            try? await Task.sleep(for: .milliseconds(150))
            send(.nod)
        }
    }

    func send(_ cue: BotFaceCue) {
        #if canImport(UIKit) && canImport(GoatClientCore)
        if !isStarting, let view, view.window != nil { return view.perform(cue) }
        #endif
        if isStarting { early.append(cue) }
    }

    /// A touch gives the face the screen's motion. Its view comes with the next update of the screen.
    func expectView() {
        early = []
        isStarting = true
    }

    /// The face lost the screen or never got it. What the finger did is over.
    func stopExpecting() {
        early = []
        isStarting = false
    }

    /// For tests.
    var waiting: Int { early.count }

    #if canImport(UIKit) && canImport(GoatClientCore)
    func attach(_ view: BotFaceMotionUIView) {
        self.view = view
        view.cues = self
    }

    /// The view is on the screen. What came before goes first, so a quick finger is not lifted before it is down.
    func start() {
        guard isStarting else { return }
        isStarting = false
        let cues = early
        early = []
        cues.forEach { view?.perform($0) }
    }
    #endif
}

/// Lets the large face of a chat look down at what the person writes. It draws nothing, so typing redraws only this.
struct BotFaceTypingWatch: View {
    let viewModel: GoatBotFullViewModel

    var body: some View {
        Color.clear
            .onChange(of: viewModel.composerText) { _, text in
                guard !text.isEmpty else { return }
                // The eyes follow the first line from left to right.
                let along = min(1, Double(text.count) / 26) * 2 - 1
                viewModel.face.cues.send(.look(x: along * 0.7, y: -1, milliseconds: 1600))
            }
            #if os(iOS)
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { note in
                guard WorkspaceKeyboardState.isKeyboard(shownBy: note) else { return }
                viewModel.face.cues.send(.look(x: 0, y: -1, milliseconds: 1000))
            }
            #endif
            .accessibilityHidden(true)
    }
}

#if canImport(UIKit)
import UIKit

/// Takes taps and sideways drags on a large face. A drag that starts up or down stays with the page.
struct BotFaceTouchArea: UIViewRepresentable {
    let id: UUID
    let cues: BotFaceCues
    let arbiter: BotFaceMotionArbiter

    func makeCoordinator() -> Hand { Hand(self) }

    func makeUIView(context: Context) -> UIView {
        let view = UIView()
        view.isAccessibilityElement = false
        let hand = context.coordinator
        view.addGestureRecognizer(UITapGestureRecognizer(target: hand, action: #selector(Hand.tapped)))
        let pan = UIPanGestureRecognizer(target: hand, action: #selector(Hand.dragged))
        pan.maximumNumberOfTouches = 1
        pan.delegate = hand
        view.addGestureRecognizer(pan)
        return view
    }

    func updateUIView(_ view: UIView, context: Context) { context.coordinator.area = self }

    static func dismantleUIView(_ view: UIView, coordinator: Hand) { coordinator.letGo() }

    @MainActor
    final class Hand: NSObject, UIGestureRecognizerDelegate {
        fileprivate var area: BotFaceTouchArea
        private var isDragging = false
        private var last: (at: CGPoint, time: CFTimeInterval) = (.zero, 0)

        fileprivate init(_ area: BotFaceTouchArea) { self.area = area }

        @objc func tapped() {
            touch(isDown: false)
            area.cues.send(.tap)
        }

        @objc func dragged(_ pan: UIPanGestureRecognizer) {
            let at = pan.translation(in: pan.view), time = CACurrentMediaTime()
            switch pan.state {
            case .began:
                isDragging = true
                touch(isDown: true)
                area.cues.send(.dragStart)
                last = (at, time)
            case .changed:
                area.cues.send(.drag(by: CGSize(width: at.x - last.at.x, height: at.y - last.at.y), milliseconds: (time - last.time) * 1000))
                last = (at, time)
            case .ended, .cancelled, .failed: letGo()
            default: break
            }
        }

        fileprivate func letGo() {
            guard isDragging else { return }
            isDragging = false
            area.cues.send(.dragEnd)
            touch(isDown: false)
        }

        private func touch(isDown: Bool) {
            let wasMoving = area.arbiter.owner == area.id
            area.arbiter.touch(area.id, isDown: isDown)
            if !wasMoving, area.arbiter.owner == area.id { area.cues.expectView() }
        }

        func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
            guard let pan = gesture as? UIPanGestureRecognizer else { return true }
            return Self.isSideways(pan.velocity(in: pan.view))
        }

        static func isSideways(_ velocity: CGPoint) -> Bool { abs(velocity.x) > abs(velocity.y) }
    }
}
#endif
