import SwiftUI

/// Device live preview screen (RN DevicePreviewScreen in DevicePreviewRouteScreen.tsx).
///
/// Full screen (the ThreadDevicePreview route, a full-screen modal): one floating glass bar at the top holds Close,
/// the device name, Home and the options menu. Tapping the dimmed stream hides the bar so the device can be used;
/// the small bar left behind, or a shake, shows it again.
///
/// Embedded (the thread inspector, when onMaximize is set): a row with Close, the name and Maximize above the
/// stream, and Home with the options menu centered below it. No shake, and the status bar stays.
public struct DevicePreviewScreenView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.locale) private var locale
    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    @Bindable public var viewModel: DevicePreviewViewModel
    public let onClose: () -> Void
    public let onMaximize: ((String?) -> Void)?

    public init(viewModel: DevicePreviewViewModel, onClose: @escaping () -> Void, onMaximize: ((String?) -> Void)? = nil) {
        self.viewModel = viewModel
        self.onClose = onClose
        self.onMaximize = onMaximize
    }

    public static let barInset: CGFloat = 4

    /// RN Math.max(insets.top, 12), measured from the physical screen edge.
    public nonisolated static func barTopInset(safeAreaTop: CGFloat) -> CGFloat {
        max(safeAreaTop, 12)
    }

    /// Additional top padding applied inside a safe-area-respecting container so the floating bar
    /// sits at `barTopInset(safeAreaTop:)` from the physical screen edge without ever entering the
    /// Dynamic Island or notch cutout.
    public nonisolated static func barSafeAreaTopPadding(safeAreaTop: CGFloat) -> CGFloat {
        barSafeAreaTopPadding(safeAreaTop: safeAreaTop, globalMinY: safeAreaTop)
    }

    /// Computes exact additional top padding when the container's own global origin `globalMinY` may
    /// differ from `safeAreaTop` (e.g., `fullScreenCover` already inset by ancestor vs direct root).
    public nonisolated static func barSafeAreaTopPadding(safeAreaTop: CGFloat, globalMinY: CGFloat) -> CGFloat {
        let originY = globalMinY.isFinite ? max(0, globalMinY) : 0
        let effectiveTop = effectiveSafeAreaTop(safeAreaTop: safeAreaTop, globalMinY: originY)
        return max(0, barTopInset(safeAreaTop: effectiveTop) - originY)
    }

    /// Resolves the effective top safe-area inset from a non-ignoring `GeometryProxy` (accounting for
    /// both `safeAreaInsets.top` and global frame origin when an ancestor container already inset it).
    public nonisolated static func effectiveSafeAreaTop(safeAreaTop: CGFloat, globalMinY: CGFloat) -> CGFloat {
        let safe = safeAreaTop.isFinite ? max(0, safeAreaTop) : 0
        let originY = globalMinY.isFinite ? max(0, globalMinY) : 0
        return max(safe, originY)
    }
    private var isEmbedded: Bool { onMaximize != nil }

    public var body: some View {
        Group {
            if isEmbedded { embeddedLayout } else { fullScreenLayout }
        }
        // RN previews only while the screen is focused and the app is in the foreground.
        .task(id: viewModel.threadId) { await viewModel.load() }
        .onChange(of: scenePhase) { _, phase in
            switch phase {
            case .active: Task { await viewModel.load() }
            case .background: viewModel.stop()
            default: break
            }
        }
        .task(id: scenePhase == .active) {
            if scenePhase == .active { await viewModel.watchDevices() }
        }
        .onChange(of: viewModel.shouldClose) { _, close in
            if close { onClose() }
        }
        .onDisappear { viewModel.stop() }
        .alert(
            viewModel.alert?.title ?? "",
            isPresented: Binding(get: { viewModel.alert != nil }, set: { if !$0 { viewModel.alert = nil } }),
            presenting: viewModel.alert
        ) { _ in
            Button(GoatL10n.sourceText("OK", locale: language), role: .cancel) { viewModel.alert = nil }
        } message: { alert in
            Text(alert.message)
        }
    }

    // MARK: Layouts

    private var fullScreenLayout: some View {
        ZStack(alignment: .top) {
            palette.sheet.color.ignoresSafeArea()
            streamArea
            // DevicePreviewRouteScreen.tsx:370-371,391: both the expanded bar and the collapsed reveal pill sit
            // max(top safe area, 12) from the screen edge. Keep GeometryReader inside the safe area (never apply
            // `.ignoresSafeArea(edges: .top)` outside it, which zeroes `proxy.safeAreaInsets.top` and pushes the
            // floating bar straight into the Dynamic Island / front camera cutout).
            GeometryReader { proxy in
                let topPadding = Self.barSafeAreaTopPadding(
                    safeAreaTop: proxy.safeAreaInsets.top,
                    globalMinY: proxy.frame(in: .global).minY
                )
                controlsLayer(topPadding: topPadding)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            }
        }
        #if os(iOS)
        .statusBarHidden(true)
        .persistentSystemOverlays(.hidden)
        .background(DevicePreviewShakeListener { viewModel.toggleControls() })
        #endif
    }

    private var embeddedLayout: some View {
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                DevicePreviewBarButton(symbol: "chevron.down", label: GoatL10n.sourceText("Hide device preview", ko: "기기 미리보기 접기", locale: language), isEnabled: true, action: onClose)
                Text(viewModel.selectedPreview?.name ?? DevicePreviewL10n.string(.devices))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityAddTraits(.isHeader)
                DevicePreviewBarButton(symbol: "arrow.up.left.and.arrow.down.right", label: GoatL10n.sourceText("Maximize device", locale: language), isEnabled: true) {
                    onMaximize?(viewModel.selectedPreview?.key)
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 8)
            streamArea
            HStack(spacing: 8) {
                DevicePreviewBarButton(symbol: "house", label: GoatL10n.sourceTextInContext("button", "Home", locale: language), isEnabled: viewModel.canControl) {
                    viewModel.press(.home)
                }
                DevicePreviewOptionsMenu(viewModel: viewModel)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity)
        }
        .background(palette.sheet.color)
    }

    // MARK: Stream area

    private var streamArea: some View {
        content
            .allowsHitTesting(!viewModel.liveAccessGate.viewOnly)
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if viewModel.liveAccessGate.viewOnly { viewOnlyBanner }
            }
    }

    @ViewBuilder
    private var content: some View {
        if viewModel.liveAccessGate.isBlocked {
            centered {
                Text(DeviceLiveAccessGate.offMessage)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
            }
        } else if case .failed(let message) = viewModel.loadState {
            centered {
                VStack(spacing: 16) {
                    Text(message)
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .multilineTextAlignment(.center)
                        .textSelection(.enabled)
                    GoatSecondaryButton(GoatL10n.sourceText("Retry", locale: language)) { Task { await viewModel.load() } }
                }
            }
        } else if viewModel.selectedPreview == nil {
            centered { ProgressView().tint(palette.icon.color) }
        } else {
            DevicePreviewStreamViewport(
                image: viewModel.displayedImage,
                status: viewModel.streamStatus,
                // Full screen, the controls layer sits over the stream while it shows (RN dim Pressable).
                acceptsInput: viewModel.acceptsStreamInput(isEmbedded: isEmbedded),
                deviceName: viewModel.selectedPreview?.name ?? GoatL10n.sourceText("Device", locale: language),
                stalledMessage: viewModel.stalledMessage,
                showsActionError: viewModel.actionError,
                isPhysical: viewModel.selectedPreview?.capabilities.isPhysicalIos == true,
                streamsLiveTouches: viewModel.streamsLiveTouches,
                keyFocusRequests: viewModel.keyFocusRequests,
                onGesture: { start, end, duration, size in
                    viewModel.perform(gestureFrom: start, to: end, durationSeconds: duration, in: size)
                },
                onPointer: { phase, location, size in viewModel.pointer(phase, at: location, in: size) },
                onPointerCancel: { viewModel.cancelPointer() },
                onKey: { press, isDown in viewModel.key(press, isDown: isDown) },
                onReconnect: { viewModel.reconnect() },
                onRetryStalled: { viewModel.retryStalled() }
            )
        }
    }

    private func centered<Content: View>(@ViewBuilder _ inner: () -> Content) -> some View {
        inner()
            .padding(.horizontal, 24)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var viewOnlyBanner: some View {
        Text(DeviceLiveAccessGate.viewOnlyMessage)
            .font(.caption)
            .foregroundStyle(palette.foregroundMuted.color)
            .frame(maxWidth: .infinity, alignment: .leading)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(palette.card.color)
            .overlay(alignment: .top) {
                Rectangle().fill(palette.border.color).frame(height: GoatTokens.Layout.hairlineWidth)
            }
    }

    // MARK: Full-screen controls

    @ViewBuilder
    private func controlsLayer(topPadding: CGFloat) -> some View {
        if viewModel.controlsVisible {
            ZStack(alignment: .top) {
                if viewModel.inputConnected {
                    Color.black.opacity(0.3)
                        .ignoresSafeArea()
                        .contentShape(Rectangle())
                        .onTapGesture { viewModel.hideControls() }
                        .accessibilityElement()
                        .accessibilityLabel(GoatL10n.sourceText("Hide device controls", locale: language))
                        .accessibilityIdentifier("device-preview-controls-backdrop")
                        .accessibilityAddTraits(.isButton)
                        .accessibilityAction { viewModel.hideControls() }
                        .accessibilitySortPriority(0)
                        .zIndex(0)
                }
                HStack(spacing: 4) {
                    DevicePreviewBarButton(symbol: "chevron.down", label: GoatL10n.sourceText("Hide device preview", ko: "기기 미리보기 접기", locale: language), isEnabled: true, action: onClose)
                    Text(viewModel.selectedPreview?.name ?? DevicePreviewL10n.string(.devices))
                        .font(.body.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                        .minimumScaleFactor(0.85)
                        .frame(maxWidth: .infinity)
                        .accessibilityAddTraits(.isHeader)
                    DevicePreviewBarButton(symbol: "house", label: GoatL10n.sourceTextInContext("button", "Home", locale: language), isEnabled: viewModel.canControl) {
                        viewModel.press(.home)
                    }
                    DevicePreviewOptionsMenu(viewModel: viewModel)
                }
                .padding(Self.barInset)
                .modifier(DevicePreviewFloatingBarStyle())
                .padding(.horizontal, 12)
                .padding(.top, topPadding)
                .accessibilityIdentifier("device-preview-controls-bar")
                .accessibilitySortPriority(1)
                .zIndex(1)
            }
            .transition(.opacity)
        } else {
            HStack(spacing: 4) {
                DevicePreviewBarButton(symbol: "chevron.down", label: GoatL10n.sourceText("Hide device preview", ko: "기기 미리보기 접기", locale: language), isEnabled: true, action: onClose)
                DevicePreviewBarButton(symbol: "ellipsis", label: GoatL10n.sourceText("Show device controls", locale: language), isEnabled: true) {
                    viewModel.showControls()
                }
            }
            .padding(Self.barInset)
            .modifier(DevicePreviewFloatingBarStyle())
            .padding(.horizontal, 12)
            .padding(.top, topPadding)
            .accessibilityIdentifier("device-preview-controls-pill")
            .transition(.opacity)
        }
    }
}
