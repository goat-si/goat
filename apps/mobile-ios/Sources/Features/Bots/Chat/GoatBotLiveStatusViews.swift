import SwiftUI

/// RN `MobileBotLiveStatusFooter` + `MobileBotActiveWorkPill`:
/// renders live phase dots (`Thinking` / `Working` / `Wrapping up`) and/or a tappable Active Work pill
/// for running background bot tasks — even when `turnRunning == false` and `phase == nil`!
struct GoatBotLiveStatusFooter: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let phase: GoatBotLivePhase?
    var activeWork: [GoatBotActiveWorkItem] = []
    var staticLayout: Bool = false
    /// The Home sheet is over the chat.
    var isCovered = false
    var onOpenActiveWork: ((GoatBotActiveWorkItem) -> Void)? = nil
    var onOpenAllWork: (() -> Void)? = nil

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        HStack(spacing: 8) {
            if let phase {
                HStack(spacing: 8) {
                    HStack(spacing: 4) {
                        ForEach(0..<3, id: \.self) { _ in
                            Circle()
                                .fill(palette.foregroundMuted.color)
                                .frame(width: GoatBotFullMetrics.liveDot, height: GoatBotFullMetrics.liveDot)
                        }
                    }
                    Text(phase.localizedLabel(locale: effectiveLocale))
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 4)
                .accessibilityElement(children: .combine)
            }

            if !activeWork.isEmpty {
                GoatBotActiveWorkPill(
                    items: activeWork,
                    staticLayout: staticLayout,
                    isCovered: isCovered,
                    onTapSingle: { item in onOpenActiveWork?(item) },
                    onTapMultiple: { onOpenAllWork?() }
                )
            }
            Spacer(minLength: 0)
        }
    }
}

/// Tappable RN-parity Active Work live pill (`MobileBotActiveWorkPill.tsx`):
/// pulsing monochrome live dot + localized running work summary. Tapping 1 item opens its worker thread
/// directly above `.goatBot`; tapping 2+ items opens the Bot Home Work sheet.
struct GoatBotActiveWorkPill: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.workspaceTabActive) private var tabActive
    let items: [GoatBotActiveWorkItem]
    var staticLayout: Bool = false
    var isCovered = false
    let onTapSingle: (GoatBotActiveWorkItem) -> Void
    let onTapMultiple: () -> Void
    /// Told when the dot starts and stops. A window without a display draws no frames to see it by.
    var onPulseChange: ((Bool) -> Void)?
    @State private var pulseDimmed = false
    @State private var isOnScreen = false

    /// The dot pulses only where someone can see it. A repeating animation costs the app every frame.
    static func pulses(isOnScreen: Bool, isCovered: Bool, tabActive: Bool, sceneActive: Bool, reduceMotion: Bool, staticLayout: Bool) -> Bool {
        isOnScreen && !isCovered && tabActive && sceneActive && !reduceMotion && !staticLayout
    }

    private var pulses: Bool {
        Self.pulses(
            isOnScreen: isOnScreen, isCovered: isCovered, tabActive: tabActive, sceneActive: scenePhase == .active,
            reduceMotion: reduceMotion, staticLayout: staticLayout
        )
    }

    private func setPulse(_ on: Bool) {
        onPulseChange?(on)
        if on {
            withAnimation(.easeInOut(duration: 1.0).repeatForever(autoreverses: true)) { pulseDimmed = true }
        } else {
            // Without this the running animation would carry on toward the new value.
            var stop = Transaction()
            stop.disablesAnimations = true
            withTransaction(stop) { pulseDimmed = false }
        }
    }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        if let first = items.first {
            let label = GoatBotHomeL10n.activeWorkPillLabel(items: items, locale: effectiveLocale)
            let a11y = GoatBotHomeL10n.activeWorkAccessibilityLabel(items: items, locale: effectiveLocale)
            Button {
                if items.count > 1 {
                    onTapMultiple()
                } else {
                    onTapSingle(first)
                }
            } label: {
                HStack(spacing: 7) {
                    Circle()
                        .fill(palette.foreground.color)
                        .frame(width: 6, height: 6)
                        .opacity(pulseDimmed ? 0.30 : 0.90)
                        .accessibilityHidden(true)
                    Text(label)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                    Image(systemName: "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .accessibilityHidden(true)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .background(palette.card.color, in: Capsule())
                .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
                .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(a11y)
            .onAppear { isOnScreen = true }
            .onDisappear { isOnScreen = false }
            .onChange(of: pulses) { _, on in setPulse(on) }
        }
    }
}
