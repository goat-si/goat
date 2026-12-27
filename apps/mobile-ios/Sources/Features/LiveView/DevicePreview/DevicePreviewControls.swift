import SwiftUI
#if canImport(CoreMotion) && os(iOS)
import CoreMotion
import UIKit
#endif

// MARK: - Bar button (RN ControlPill / SheetCloseButton)

/// 44 pt round control. Disabled keeps its place and draws in iconMuted (>= 3:1 on the bar in both palettes).
struct DevicePreviewBarButton: View {
    @Environment(\.goatPalette) private var palette
    let symbol: String
    let label: String
    let isEnabled: Bool
    let action: () -> Void

    init(symbol: String, label: String, isEnabled: Bool, action: @escaping () -> Void) {
        self.symbol = symbol
        self.label = label
        self.isEnabled = isEnabled
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: GoatTokens.Layout.headerIconSize - 1, weight: .medium))
                .foregroundStyle(isEnabled ? palette.icon.color : palette.iconMuted.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color, in: Circle())
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .disabled(!isEnabled)
        .accessibilityLabel(label)
    }
}

// MARK: - Options menu (RN DeviceOptionsMenu)

/// Devices (inline, when the thread has more than one), Retry host, Check device tool versions, Device tool
/// versions, Reload stream, Back, App switcher, Rotate device and Shut down device, each only where RN shows it.
struct DevicePreviewOptionsMenu: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: DevicePreviewViewModel

    private func t(_ key: DevicePreviewL10n.Key) -> String {
        DevicePreviewL10n.string(key, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    init(viewModel: DevicePreviewViewModel) {
        self.viewModel = viewModel
    }

    var body: some View {
        Menu {
            if viewModel.previews.count > 1 {
                // System inline picker: the chosen device gets the menu checkmark, name over subtitle.
                Picker(t(.devices), selection: Binding(
                    get: { viewModel.selectedPreview?.key ?? "" },
                    set: { viewModel.select($0) }
                )) {
                    ForEach(viewModel.previews) { device in
                        VStack(alignment: .leading) {
                            Text(device.name)
                            if !device.description.isEmpty { Text(device.description) }
                        }
                        .tag(device.key)
                    }
                }
                .pickerStyle(.inline)
            }
            ForEach(viewModel.snapshot?.retryableHosts ?? []) { host in
                Button(String(format: t(.retryHost), host.label), systemImage: "arrow.clockwise") {
                    Task { await viewModel.retry(host: host) }
                }
            }
            if viewModel.snapshot?.supportsToolInspection == true {
                Button(t(.checkVersions), systemImage: "arrow.clockwise") {
                    Task { await viewModel.checkToolVersions() }
                }
            }
            Button(t(.versions), systemImage: "info.circle") { viewModel.showToolVersions() }
            Button(t(.reload), systemImage: "arrow.clockwise") { viewModel.reconnect() }
                .disabled(viewModel.selectedPreview == nil || viewModel.isShuttingDown)
            if viewModel.selectedPreview?.capabilities.canBack == true {
                Button(t(.back), systemImage: "arrow.left") { viewModel.press(.back) }
                    .disabled(!viewModel.canControl)
            }
            Button(t(.appSwitcher), systemImage: "square.on.square") { viewModel.press(.appSwitcher) }
                .disabled(!viewModel.canControl)
            if viewModel.selectedPreview?.capabilities.canRotate == true {
                Button(t(.rotate), systemImage: "arrow.clockwise") { viewModel.press(.rotate) }
                    .disabled(!viewModel.canControl)
            }
            if viewModel.offersRemove {
                Button(t(viewModel.isRemoving ? .removing : .remove), systemImage: "minus.circle") {
                    Task { await viewModel.removeFromThread() }
                }
                .disabled(!viewModel.canRemoveFromThread)
            }
            if viewModel.selectedPreview?.capabilities.canShutdown == true {
                Button(t(viewModel.isShuttingDown ? .shuttingDown : .shutDown), systemImage: "power") {
                    Task { await viewModel.shutDownDevice() }
                }
                .disabled(!viewModel.canShutDown)
            }
        } label: {
            Image(systemName: "ellipsis")
                .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .medium))
                .foregroundStyle(palette.icon.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color, in: Circle())
                .contentShape(Circle())
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .accessibilityLabel(t(.options))
    }
}

/// The one floating surface of the screen, like RN GlassSurface (DevicePreviewRouteScreen.tsx): native Liquid Glass
/// on iOS 26 and later; elsewhere (older iOS, macOS SwiftPM) frosted material with a 0.5 pt specular rim and the
/// RN floating shadow (radius 16, y 8), so it never reads as a flat opaque slab.
struct DevicePreviewFloatingBarStyle: ViewModifier {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.devicePreviewPrefersFrostedBar) private var prefersFrosted

    /// Card tint over the frosted material. Tested: token ink keeps 4.5:1 and icons 3:1 over black and white pictures.
    static let frostedTintOpacity: Double = 0.75

    init() {}

    func body(content: Content) -> some View {
        #if os(iOS)
        if #available(iOS 26.0, *), !prefersFrosted {
            GlassEffectContainer {
                // Tinted toward the card surface so the token ink keeps its contrast over any device picture.
                content.glassEffect(.regular.tint(palette.card.color.opacity(0.55)).interactive(), in: Capsule())
            }
        } else {
            frosted(content)
        }
        #else
        frosted(content)
        #endif
    }

    private func frosted(_ content: Content) -> some View {
        content
            // Frosted material with the same card tint as the glass, so the token ink stays readable over any
            // device picture (and where a renderer skips the blur).
            .background {
                Capsule()
                    .fill(.ultraThinMaterial)
                    .overlay(Capsule().fill(palette.card.color.opacity(Self.frostedTintOpacity)))
            }
            .overlay(
                Capsule()
                    .strokeBorder(
                        Color.white.opacity(colorScheme == .dark ? 0.16 : 0.55),
                        lineWidth: GoatTokens.Layout.hairlineWidth
                    )
            )
            .shadow(color: Color.black.opacity(colorScheme == .dark ? 0.32 : 0.12), radius: 16, x: 0, y: 8)
    }
}

private struct DevicePreviewPrefersFrostedBarKey: EnvironmentKey {
    static let defaultValue = false
}

extension EnvironmentValues {
    /// Draws the floating bar with the frosted fallback even where Liquid Glass exists. Only headless snapshot
    /// rendering sets it, because CALayer rendering cannot draw Liquid Glass.
    var devicePreviewPrefersFrostedBar: Bool {
        get { self[DevicePreviewPrefersFrostedBarKey.self] }
        set { self[DevicePreviewPrefersFrostedBarKey.self] = newValue }
    }
}

#if canImport(CoreMotion) && os(iOS)
/// Feeds the accelerometer into DeviceShakeDetector (RN expo-sensors at 50 ms) and plays a selection haptic on
/// each shake.
@MainActor
final class DevicePreviewShakeMonitor {
    private let motion = CMMotionManager()
    private let feedback = UISelectionFeedbackGenerator()
    private var detector = DeviceShakeDetector()
    var onShake: (@MainActor () -> Void)?

    func start() {
        guard motion.isAccelerometerAvailable, !motion.isAccelerometerActive else { return }
        detector = DeviceShakeDetector()
        motion.accelerometerUpdateInterval = 0.05
        motion.startAccelerometerUpdates(to: .main) { [weak self] data, _ in
            guard let data else { return }
            let x = data.acceleration.x
            let y = data.acceleration.y
            let z = data.acceleration.z
            let timestampMs = data.timestamp * 1_000
            MainActor.assumeIsolated { self?.ingest(x: x, y: y, z: z, timestampMs: timestampMs) }
        }
    }

    func stop() {
        motion.stopAccelerometerUpdates()
    }

    private func ingest(x: Double, y: Double, z: Double, timestampMs: Double) {
        guard detector.isShake(x: x, y: y, z: z, timestampMs: timestampMs) else { return }
        feedback.selectionChanged()
        onShake?()
    }
}

/// Listens for shakes while the screen is shown and the app is active.
struct DevicePreviewShakeListener: View {
    let onShake: @MainActor () -> Void
    @Environment(\.scenePhase) private var scenePhase
    @State private var monitor = DevicePreviewShakeMonitor()

    init(onShake: @escaping @MainActor () -> Void) {
        self.onShake = onShake
    }

    var body: some View {
        Color.clear
            .onAppear {
                monitor.onShake = onShake
                monitor.start()
            }
            .onDisappear { monitor.stop() }
            .onChange(of: scenePhase) { _, phase in
                if phase == .active { monitor.start() } else { monitor.stop() }
            }
    }
}
#endif

// MARK: - Device preview button (RN device-preview-button.tsx)

/// The device button of the floating working control: compact shows the phone glyph with a count badge for more
/// than one device; expanded adds "One device open" or "N devices open".
public struct DevicePreviewButton: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    public let count: Int
    public let compact: Bool
    public let action: () -> Void

    public init(count: Int, compact: Bool = true, action: @escaping () -> Void) {
        self.count = count
        self.compact = compact
        self.action = action
    }

    public var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Image(systemName: "iphone")
                    .font(.system(size: 20, weight: .regular))
                    .foregroundStyle(palette.icon.color)
                if !compact {
                    Text(GoatL10n.sourceText(count == 1 ? "One device open" : "\(count) devices open", locale: language))
                        .goatFont(.caption, emphasized: true)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                }
            }
            .padding(.horizontal, compact ? 0 : 16)
            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
            .overlay(alignment: .topTrailing) {
                if compact, count > 1 {
                    Text("\(count)")
                        .font(.system(size: GoatTypography.minimumPointSize, weight: .semibold))
                        .monospacedDigit()
                        .foregroundStyle(palette.primaryForeground.color)
                        .padding(.horizontal, 5)
                        .frame(minWidth: 18, minHeight: 18)
                        .background(palette.primary.color, in: Capsule())
                        .padding(4)
                }
            }
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(GoatL10n.sourceText(count == 1 ? "View device" : "View \(count) devices", locale: language))
        .accessibilityHint(GoatL10n.sourceText("Watch and control devices open in this thread", locale: language))
    }
}
