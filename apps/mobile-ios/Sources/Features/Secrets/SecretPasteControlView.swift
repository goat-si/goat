import SwiftUI
import UniformTypeIdentifiers

/// The system paste button. A tap on it is the permission, so iOS shows no paste alert, and the app never reads the clipboard
/// on its own.
#if os(iOS)
struct SecretPasteControlView: UIViewRepresentable {
    @Environment(\.goatPalette) private var palette
    let onPaste: (String) -> Void

    final class Target: UIView {
        var onPaste: (String) -> Void = { _ in }
        private var control: UIPasteControl?

        override init(frame: CGRect) {
            super.init(frame: frame)
            pasteConfiguration = UIPasteConfiguration(acceptableTypeIdentifiers: [UTType.utf8PlainText.identifier, UTType.plainText.identifier])
        }

        @available(*, unavailable) required init?(coder: NSCoder) { nil }

        /// `UIPasteControl` takes its colours only when it is made.
        func install(foreground: UIColor, background: UIColor) {
            if let control, control.configuration.baseForegroundColor == foreground, control.configuration.baseBackgroundColor == background { return }
            control?.removeFromSuperview()
            let configuration = UIPasteControl.Configuration()
            configuration.displayMode = .iconOnly
            configuration.cornerStyle = .capsule
            configuration.baseForegroundColor = foreground
            configuration.baseBackgroundColor = background
            let next = UIPasteControl(configuration: configuration)
            next.target = self
            next.frame = bounds
            next.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            addSubview(next)
            control = next
        }

        override func paste(itemProviders: [NSItemProvider]) {
            guard let provider = itemProviders.first(where: { $0.canLoadObject(ofClass: NSString.self) }) else { return }
            _ = provider.loadObject(ofClass: NSString.self) { [weak self] value, _ in
                guard let text = value as? String else { return }
                Task { @MainActor in self?.onPaste(text) }
            }
        }
    }

    func makeUIView(context: Context) -> Target { Target(frame: CGRect(x: 0, y: 0, width: 40, height: 34)) }

    func updateUIView(_ view: Target, context: Context) {
        view.onPaste = onPaste
        view.install(foreground: UIColor(palette.foreground.color), background: UIColor(palette.recessedTray.color))
    }
}
#else
struct SecretPasteControlView: View {
    let onPaste: (String) -> Void
    var body: some View {
        PasteButton(payloadType: String.self) { if let text = $0.first { onPaste(text) } }.labelStyle(.iconOnly)
    }
}
#endif
