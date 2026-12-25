import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Where the overlay window takes touches, in window coordinates. Every other touch goes to the app below.
@MainActor
final class VoiceOverlayRegions {
    private(set) var frames: [String: CGRect] = [:]

    func set(_ frame: CGRect?, for id: String) {
        frames[id] = frame
    }

    func contains(_ point: CGPoint) -> Bool {
        frames.values.contains { $0.contains(point) }
    }
}

extension EnvironmentValues {
    @Entry var voiceOverlayRegions: VoiceOverlayRegions?
}

extension View {
    /// Marks this view as touchable in the overlay window while it is on screen.
    func voiceOverlayRegion(_ id: String) -> some View {
        modifier(VoiceOverlayRegionModifier(id: id))
    }
}

private struct VoiceOverlayRegionModifier: ViewModifier {
    @Environment(\.voiceOverlayRegions) private var regions
    let id: String

    func body(content: Content) -> some View {
        content
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { regions?.set($0, for: id) }
            .onDisappear { regions?.set(nil, for: id) }
    }
}

#if os(iOS)
/// Touches outside the pills fall through; a presented call takes the whole window.
final class VoiceOverlayWindow: UIWindow {
    let regions: VoiceOverlayRegions

    init(windowScene: UIWindowScene, regions: VoiceOverlayRegions) {
        self.regions = regions
        super.init(windowScene: windowScene)
        windowLevel = .normal + 1
        backgroundColor = .clear
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
        rootViewController?.presentedViewController != nil || regions.contains(point)
    }
}

/// Puts the overlay in a window above the one this view is in, sheets included. The window is hidden while there is
/// neither a call nor a floating dictation.
struct VoiceOverlayWindowHost: UIViewRepresentable {
    let overlay: AnyView
    let regions: VoiceOverlayRegions
    let colorScheme: ColorScheme
    let isPresentingCall: Bool
    let hasContent: Bool

    func makeCoordinator() -> Coordinator { Coordinator(regions: regions) }

    func makeUIView(context: Context) -> AnchorView {
        let view = AnchorView()
        view.isUserInteractionEnabled = false
        view.onMove = { [weak coordinator = context.coordinator] in coordinator?.attach(to: $0) }
        return view
    }

    func updateUIView(_ view: AnchorView, context: Context) {
        context.coordinator.update(self)
    }

    static func dismantleUIView(_ view: AnchorView, coordinator: Coordinator) {
        view.onMove = nil
        coordinator.tearDown()
    }

    final class AnchorView: UIView {
        var onMove: ((UIWindow?) -> Void)?

        override func didMoveToWindow() {
            super.didMoveToWindow()
            onMove?(window)
        }
    }

    @MainActor
    final class Coordinator {
        private let regions: VoiceOverlayRegions
        private let hosting = UIHostingController(rootView: AnyView(EmptyView()))
        private weak var appWindow: UIWindow?
        private(set) var window: VoiceOverlayWindow?
        private var hasContent = false
        private var isPresentingCall = false
        /// VoiceOver walks every window of the app, so a cover in this one does not keep it out of the app's.
        private let appCover = VoiceOverlayCover<UIWindow>(
            isHidden: { $0.accessibilityElementsHidden },
            setHidden: { $0.accessibilityElementsHidden = $1 }
        )

        init(regions: VoiceOverlayRegions) {
            self.regions = regions
            hosting.view.backgroundColor = .clear
        }

        func attach(to appWindow: UIWindow?) {
            guard let appWindow, let scene = appWindow.windowScene else {
                appCover.cover(nil)
                return
            }
            self.appWindow = appWindow
            if window?.windowScene !== scene {
                window?.isHidden = true
                window = VoiceOverlayWindow(windowScene: scene, regions: regions)
                window?.rootViewController = hosting
            }
            refresh()
        }

        func update(_ host: VoiceOverlayWindowHost) {
            hosting.rootView = host.overlay
            hosting.overrideUserInterfaceStyle = host.colorScheme == .dark ? .dark : .light
            hasContent = host.hasContent
            isPresentingCall = host.isPresentingCall
            refresh()
        }

        func tearDown() {
            appCover.cover(nil)
            returnKeyToApp()
            window?.isHidden = true
            window?.rootViewController = nil
            window = nil
        }

        private func refresh() {
            guard let window else { return }
            let coversApp = hasContent && isPresentingCall
            window.accessibilityViewIsModal = coversApp
            appCover.cover(coversApp ? appWindow : nil)
            if hasContent {
                window.isHidden = false
                // The message field of the call needs the keyboard, which goes to the key window.
                if isPresentingCall { window.makeKey() } else { returnKeyToApp() }
            } else if !window.isHidden {
                returnKeyToApp()
                hideAfterDismissal()
            }
        }

        /// The call's cover slides away before its window goes.
        private func hideAfterDismissal() {
            guard !hasContent, let window else { return }
            guard hosting.presentedViewController != nil else {
                window.isHidden = true
                return
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(100)) { [weak self] in
                MainActor.assumeIsolated { self?.hideAfterDismissal() }
            }
        }

        private func returnKeyToApp() {
            if window?.isKeyWindow == true { appWindow?.makeKey() }
        }
    }
}
#endif
