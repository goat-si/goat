import SwiftUI

/// The collapsed call (RN `LiveCallPill.tsx`): thread, state in words and time, with Mute and End. Tapping it returns
/// to the call. Draws nothing while the call is expanded or there is none.
public struct LiveCallPillView: View {
    static let height: CGFloat = 52
    static let maxWidth: CGFloat = 340

    @Environment(\.goatPalette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private let store: ThreadLiveVoiceSessionStore
    private let presenterID: UUID?

    /// `presenterID` is the view that presents the call when this pill is tapped.
    public init(store: ThreadLiveVoiceSessionStore, presenterID: UUID? = nil) {
        self.store = store
        self.presenterID = presenterID
    }

    public var body: some View {
        if store.showsMinimizedPill, let controller = store.controller {
            capsule(controller)
        }
    }

    static func statusText(_ controller: LiveVoiceV2SessionController) -> String {
        if controller.phase.isActiveSession {
            if controller.pendingApprovalCount > 0 { return "Waiting for your OK" }
            if controller.isMuted { return "Muted" }
        }
        return controller.phase.displayLabel
    }

    private func capsule(_ controller: LiveVoiceV2SessionController) -> some View {
        let isActive = controller.phase.isActiveSession
        let status = Self.statusText(controller)
        return HStack(spacing: 0) {
            Button {
                store.expand(from: presenterID)
            } label: {
                HStack(spacing: 8) {
                    audioDot(controller)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(store.threadTitle ?? "Live Voice")
                            .font(GoatTokens.Typography.pill)
                            .foregroundStyle(palette.foreground.color)
                        HStack(spacing: 4) {
                            Text(status)
                                .foregroundStyle(isActive ? palette.foregroundMuted.color : palette.danger.color)
                            if isActive {
                                Text("· " + VoiceComposerPresentation.formatElapsed(controller.elapsedSeconds))
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .goatTabularDigits()
                                    .layoutPriority(1)
                            }
                        }
                        .font(GoatTokens.Typography.badge)
                    }
                    .lineLimit(1)
                    Spacer(minLength: 0)
                }
                .frame(maxHeight: .infinity)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Return to call")
            .accessibilityValue("\(store.threadTitle ?? "Live Voice"), \(status)")

            if isActive {
                Button {
                    Task { await controller.toggleMute() }
                } label: {
                    Image(systemName: controller.isMuted ? "mic.slash.fill" : "mic.fill")
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel(controller.isMuted ? "Unmute" : "Mute")
            }

            Button {
                Task { await store.endAndDismiss(reason: "user_end") }
            } label: {
                Image(systemName: "phone.down.fill")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(palette.primaryForeground.color)
                    .frame(width: 36, height: 36)
                    .background(palette.primary.color, in: Circle())
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("End call")
        }
        .padding(.leading, 14)
        .padding(.trailing, 4)
        .frame(maxWidth: Self.maxWidth)
        .frame(height: Self.height)
        .background(palette.card.color, in: Capsule())
        .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
        .dynamicTypeSize(...DynamicTypeSize.xxLarge)
    }

    /// Follows the voice level; hollow while muted, a warning sign after the call dropped.
    @ViewBuilder
    private func audioDot(_ controller: LiveVoiceV2SessionController) -> some View {
        if controller.phase == .error {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(palette.danger.color)
                .frame(width: 18, height: 18)
        } else {
            let level = reduceMotion || controller.isMuted ? 0 : controller.audioLevel
            ZStack {
                if controller.isMuted {
                    Circle().strokeBorder(palette.foregroundMuted.color, lineWidth: 1.5)
                } else {
                    Circle().fill(palette.primary.color)
                }
            }
            .frame(width: 10, height: 10)
            .scaleEffect(1 + min(1, max(0, level)) * 0.8)
            .animation(reduceMotion ? nil : .easeOut(duration: 0.14), value: level)
            .frame(width: 18, height: 18)
        }
    }
}
