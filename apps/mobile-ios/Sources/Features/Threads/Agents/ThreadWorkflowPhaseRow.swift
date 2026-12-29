import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Where the run is: "Phase 2 of 3", the phase's title and how many of its agents are done.
struct ThreadWorkflowPhaseRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let phase: FfiWorkflowPhase

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text(ThreadWorkflowCopy.phase(phase.position, phase.count, effectiveLocale))
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize()
            Text(phase.title)
                .foregroundStyle(palette.foreground.color)
                .lineSpacing(GoatTypography.hangulLineSpacing(for: phase.title, locale: effectiveLocale))
                .lineLimit(2)
                .frame(maxWidth: .infinity, alignment: .leading)
            Text(verbatim: "\(phase.done)/\(phase.total)")
                .monospacedDigit()
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize()
        }
        .goatFont(.workLog)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel([
            ThreadWorkflowCopy.phase(phase.position, phase.count, effectiveLocale), phase.title,
            ThreadWorkflowCopy.agentsDone(phase.done, phase.total, effectiveLocale),
        ].joined(separator: ", "))
    }
}

/// One segment for each phase, as wide as its share of the agents. The rows beside it say the same in words.
struct ThreadWorkflowPhaseStrip: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let phases: [FfiWorkflowPhase]

    private static let gap: CGFloat = 2
    private static let height: CGFloat = 4

    /// Segment widths that fill `width`. A phase without agents yet still shows as a sliver.
    static func widths(_ totals: [UInt32], in width: CGFloat) -> [CGFloat] {
        let free = max(0, width - gap * CGFloat(max(0, totals.count - 1)))
        let weights = totals.map { CGFloat(max(1, $0)) }
        let sum = weights.reduce(0, +)
        return sum == 0 ? [] : weights.map { free * $0 / sum }
    }

    var body: some View {
        GeometryReader { proxy in
            let widths = Self.widths(phases.map(\.total), in: proxy.size.width)
            HStack(spacing: Self.gap) {
                ForEach(Array(zip(phases, widths)), id: \.0.index) { phase, width in
                    let unit = width / CGFloat(max(1, phase.total))
                    HStack(spacing: 0) {
                        palette.foreground.color.frame(width: unit * CGFloat(phase.done))
                        palette.danger.color.frame(width: unit * CGFloat(phase.failed))
                        Spacer(minLength: 0)
                    }
                    .frame(width: width, height: Self.height)
                    .background(palette.border.color)
                    .clipShape(Capsule())
                }
            }
            .animation(reduceMotion ? nil : ThreadWorkLogMetrics.disclosureAnimation, value: phases)
        }
        .frame(height: Self.height)
        .accessibilityHidden(true)
    }
}
