import CoreGraphics
import SwiftUI

/// The live device screen (RN DeviceStreamWebView / PhysicalIosDevicePreview). Touches map through the aspect-fit
/// rectangle of the frame; status overlays cover the picture until it streams. The hub viewer streams the finger
/// as it moves and forwards hardware keys; a physical iPhone takes one tap per touch.
public struct DevicePreviewStreamViewport: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    public let image: CGImage?
    public let status: DeviceStreamStatus
    public let acceptsInput: Bool
    public let deviceName: String
    public let stalledMessage: String?
    public let showsActionError: Bool
    public let isPhysical: Bool
    public let streamsLiveTouches: Bool
    public let keyFocusRequests: Int
    public let onGesture: (CGPoint, CGPoint, Double, CGSize) -> Void
    public let onPointer: (DeviceTouchPhase, CGPoint, CGSize) -> Void
    public let onPointerCancel: () -> Void
    public let onKey: @MainActor (DeviceKeyPress, Bool) -> Void
    public let onReconnect: () -> Void
    public let onRetryStalled: () -> Void
    @State private var dragStartTime: Date?
    @State private var pointerActive = false
    @GestureState private var fingerDown = false

    public init(
        image: CGImage?, status: DeviceStreamStatus, acceptsInput: Bool, deviceName: String,
        stalledMessage: String?, showsActionError: Bool, isPhysical: Bool = false, streamsLiveTouches: Bool = false,
        keyFocusRequests: Int = 0,
        onGesture: @escaping (CGPoint, CGPoint, Double, CGSize) -> Void,
        onPointer: @escaping (DeviceTouchPhase, CGPoint, CGSize) -> Void = { _, _, _ in },
        onPointerCancel: @escaping () -> Void = {},
        onKey: @escaping @MainActor (DeviceKeyPress, Bool) -> Void = { _, _ in },
        onReconnect: @escaping () -> Void,
        onRetryStalled: @escaping () -> Void
    ) {
        self.image = image
        self.status = status
        self.acceptsInput = acceptsInput
        self.deviceName = deviceName
        self.stalledMessage = stalledMessage
        self.showsActionError = showsActionError
        self.isPhysical = isPhysical
        self.streamsLiveTouches = streamsLiveTouches
        self.keyFocusRequests = keyFocusRequests
        self.onGesture = onGesture
        self.onPointer = onPointer
        self.onPointerCancel = onPointerCancel
        self.onKey = onKey
        self.onReconnect = onReconnect
        self.onRetryStalled = onRetryStalled
    }

    /// What VoiceOver announces when it changes (RN accessibilityLiveRegion="polite" and role="alert").
    private var announcement: String? {
        if case .error(let message) = status { return message }
        if image != nil, let stalledMessage { return stalledMessage }
        return showsActionError ? DevicePreviewViewModel.actionErrorMessage : nil
    }

    public var body: some View {
        GeometryReader { geometry in
            ZStack {
                palette.sheet.color
                if let image {
                    Image(decorative: image, scale: 1)
                        .resizable()
                        .interpolation(.medium)
                        .aspectRatio(contentMode: .fit)
                        .frame(width: geometry.size.width, height: geometry.size.height)
                        .accessibilityLabel(GoatL10n.sourceText("\(deviceName) screen", locale: language))
                }
                statusOverlay
            }
            .frame(width: geometry.size.width, height: geometry.size.height)
            .contentShape(Rectangle())
            .gesture(
                streamsLiveTouches ? AnyGesture(liveTouchGesture(in: geometry.size).map { _ in () })
                    : AnyGesture(dragGesture(in: geometry.size).map { _ in () }),
                including: acceptsInput && image != nil ? .all : .subviews
            )
            .overlay(alignment: .bottom) { banners }
            #if os(iOS)
            .background(
                DevicePreviewKeyCapture(
                    isEnabled: acceptsInput && streamsLiveTouches && image != nil,
                    focusRequests: keyFocusRequests,
                    onKey: onKey
                )
            )
            #endif
        }
        // A finger the system took away (no onEnded) ends where it last was.
        .onChange(of: fingerDown) { _, down in
            if !down, pointerActive {
                pointerActive = false
                onPointerCancel()
            }
        }
        .onChange(of: announcement) { _, message in
            if let message { AccessibilityNotification.Announcement(message).post() }
        }
    }

    private func dragGesture(in size: CGSize) -> some Gesture {
        DragGesture(minimumDistance: 0, coordinateSpace: .local)
            .onChanged { value in
                if dragStartTime == nil { dragStartTime = value.time }
            }
            .onEnded { value in
                let duration = value.time.timeIntervalSince(dragStartTime ?? value.time)
                dragStartTime = nil
                onGesture(value.startLocation, value.location, max(0, duration), size)
            }
    }

    /// Hub viewer: begin when the finger lands, move as it moves, end when it lifts (device-stream.browser.ts:167-185).
    private func liveTouchGesture(in size: CGSize) -> some Gesture {
        DragGesture(minimumDistance: 0, coordinateSpace: .local)
            .updating($fingerDown) { _, down, _ in down = true }
            .onChanged { value in
                if !pointerActive {
                    pointerActive = true
                    onPointer(.begin, value.startLocation, size)
                }
                if value.location != value.startLocation { onPointer(.move, value.location, size) }
            }
            .onEnded { value in
                guard pointerActive else { return }
                pointerActive = false
                onPointer(.end, value.location, size)
            }
    }

    @ViewBuilder
    private var statusOverlay: some View {
        switch status {
        case .connecting, .idle:
            if image == nil {
                VStack(spacing: 16) {
                    ProgressView().tint(palette.icon.color)
                    Text(DevicePreviewStatusCopy.connecting(isPhysical: isPhysical))
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .accessibilityElement(children: .combine)
            }
        case .error(let message):
            ZStack {
                palette.sheet.color
                VStack(spacing: 16) {
                    Text(message)
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .multilineTextAlignment(.center)
                        .textSelection(.enabled)
                    GoatSecondaryButton(DevicePreviewStatusCopy.retryTitle(isPhysical: isPhysical), action: onReconnect)
                }
                .padding(.horizontal, 24)
            }
        case .streaming:
            EmptyView()
        }
    }

    /// Physical iOS: a stalled poll keeps the last picture with a Retry, and a failed action says so.
    @ViewBuilder
    private var banners: some View {
        if (image != nil && stalledMessage != nil) || showsActionError {
            VStack(spacing: 8) {
                if image != nil, let stalledMessage {
                    HStack(spacing: 8) {
                        Text(stalledMessage)
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        GoatSecondaryButton(GoatL10n.sourceText("Retry", locale: language), action: onRetryStalled)
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .accessibilityElement(children: .contain)
                }
                if showsActionError {
                    Text(DevicePreviewViewModel.actionErrorMessage)
                        .font(.footnote)
                        .foregroundStyle(palette.foreground.color)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: .infinity)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 8)
        }
    }
}
