import CoreGraphics
import SwiftUI

/// The live device screen (RN DeviceStreamWebView / PhysicalIosDevicePreview). Touches map through the aspect-fit
/// rectangle of the frame; status overlays cover the picture until it streams.
public struct DevicePreviewStreamViewport: View {
    @Environment(\.goatPalette) private var palette
    public let image: CGImage?
    public let status: DeviceStreamStatus
    public let acceptsInput: Bool
    public let deviceName: String
    public let stalledMessage: String?
    public let showsActionError: Bool
    public let onGesture: (CGPoint, CGPoint, Double, CGSize) -> Void
    public let onReconnect: () -> Void
    public let onRetryStalled: () -> Void
    @State private var dragStartTime: Date?

    public init(
        image: CGImage?, status: DeviceStreamStatus, acceptsInput: Bool, deviceName: String,
        stalledMessage: String?, showsActionError: Bool,
        onGesture: @escaping (CGPoint, CGPoint, Double, CGSize) -> Void, onReconnect: @escaping () -> Void,
        onRetryStalled: @escaping () -> Void
    ) {
        self.image = image
        self.status = status
        self.acceptsInput = acceptsInput
        self.deviceName = deviceName
        self.stalledMessage = stalledMessage
        self.showsActionError = showsActionError
        self.onGesture = onGesture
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
                        .accessibilityLabel("\(deviceName) screen")
                }
                statusOverlay
            }
            .frame(width: geometry.size.width, height: geometry.size.height)
            .contentShape(Rectangle())
            .gesture(dragGesture(in: geometry.size), including: acceptsInput && image != nil ? .all : .subviews)
            .overlay(alignment: .bottom) { banners }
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

    @ViewBuilder
    private var statusOverlay: some View {
        switch status {
        case .connecting, .idle:
            if image == nil {
                VStack(spacing: 16) {
                    ProgressView().tint(palette.icon.color)
                    Text("Connecting to device…")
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
                    GoatSecondaryButton("Reconnect", action: onReconnect)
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
                        GoatSecondaryButton("Retry", action: onRetryStalled)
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
