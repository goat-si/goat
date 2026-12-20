#if os(iOS)
import SwiftUI
import UIKit

/// Hardware keys for the hub viewer (P3C-11; device-stream.browser.ts:186-190 forwards keydown and keyup while the
/// picture has focus). A plain UIView that becomes first responder takes UIPress events, including key-up, without
/// raising the software keyboard; RN's canvas gets only hardware keys too. It focuses on each hub pointer-down
/// (device-stream.browser.ts:170-172) and resigns as soon as input is not allowed.
struct DevicePreviewKeyCapture: UIViewRepresentable {
    let isEnabled: Bool
    let focusRequests: Int
    let onKey: @MainActor (DeviceKeyPress, Bool) -> Void

    init(isEnabled: Bool, focusRequests: Int, onKey: @escaping @MainActor (DeviceKeyPress, Bool) -> Void) {
        self.isEnabled = isEnabled
        self.focusRequests = focusRequests
        self.onKey = onKey
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> KeyCaptureView {
        let view = KeyCaptureView()
        view.backgroundColor = .clear
        view.isUserInteractionEnabled = false
        view.isAccessibilityElement = false
        return view
    }

    func updateUIView(_ view: KeyCaptureView, context: Context) {
        view.onKey = onKey
        view.isCaptureEnabled = isEnabled
        guard isEnabled else {
            if view.isFirstResponder { view.resignFirstResponder() }
            return
        }
        guard focusRequests != context.coordinator.lastFocusRequest else { return }
        context.coordinator.lastFocusRequest = focusRequests
        Task { @MainActor in view.becomeFirstResponder() }
    }

    final class Coordinator {
        var lastFocusRequest = 0
    }

    final class KeyCaptureView: UIView {
        var onKey: (@MainActor (DeviceKeyPress, Bool) -> Void)?
        var isCaptureEnabled = false

        override var canBecomeFirstResponder: Bool { isCaptureEnabled }

        override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
            if !forward(presses, isDown: true) { super.pressesBegan(presses, with: event) }
        }

        override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
            if !forward(presses, isDown: false) { super.pressesEnded(presses, with: event) }
        }

        override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
            if !forward(presses, isDown: false) { super.pressesCancelled(presses, with: event) }
        }

        private func forward(_ presses: Set<UIPress>, isDown: Bool) -> Bool {
            guard isCaptureEnabled, let onKey else { return false }
            var handled = false
            for press in presses {
                guard let key = press.key else { continue }
                handled = true
                onKey(
                    DeviceKeyPress(
                        hidUsage: key.keyCode.rawValue,
                        characters: key.characters,
                        command: key.modifierFlags.contains(.command),
                        control: key.modifierFlags.contains(.control)
                    ),
                    isDown
                )
            }
            return handled
        }
    }
}
#endif
