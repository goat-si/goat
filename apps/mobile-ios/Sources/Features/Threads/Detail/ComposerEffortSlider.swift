import SwiftUI

/// Monochrome provider vector glyph backed by `GoatProviderGlyph` (`PHIL-03`, `ICON-PROVIDER-01`).
struct ComposerProviderMark: View {
    @Environment(\.goatPalette) private var palette
    let providerLabel: String?
    var size: CGFloat = 16

    var resolvedProvider: GoatProviderKind {
        GoatProviderKind.resolve(providerLabel)
    }

    var body: some View {
        GoatProviderGlyph(kind: resolvedProvider, size: size, renderingMode: .monochrome, decorative: true)
            .foregroundStyle(palette.icon.color)
    }
}

/// Speed glyph: outline bolt for Standard, one filled bolt for Fast, two for Ultrafast. Monochrome, no glow.
struct ComposerSpeedGlyph: View {
    @Environment(\.goatPalette) private var palette
    let level: ComposerSpeedTier
    var size: CGFloat = 16
    var tint: Color?

    var body: some View {
        HStack(spacing: -size / 4) {
            Image(systemName: level == .standard ? "bolt" : "bolt.fill")
            if level == .ultrafast {
                Image(systemName: "bolt.fill")
            }
        }
        .font(.system(size: size, weight: .medium))
        .foregroundStyle(tint ?? palette.icon.color)
        .accessibilityHidden(true)
    }
}

/// Accessibility summary for `ComposerEffortSlider`, guarding single-step or empty rails so VoiceOver
/// never advertises an adjustable `0 / (1 - 1)` slider or emits `"nan"`, while preserving a VoiceOver
/// activate path when a single-step slider must commit (leaving Persistent or saving a fallback stop).
struct ComposerEffortSliderAccessibility: Sendable, Equatable {
    let value: String
    let isAdjustable: Bool
    let isActivatable: Bool

    static func resolve(
        effortSteps steps: [ComposerEffortStep],
        index: Int?,
        isInteractive: Bool,
        commitsCurrentStep: Bool = false
    ) -> ComposerEffortSliderAccessibility {
        guard !steps.isEmpty, let index, steps.indices.contains(index) else {
            return ComposerEffortSliderAccessibility(
                value: "Not available",
                isAdjustable: false,
                isActivatable: false
            )
        }
        let trimmed = steps[index].label.trimmingCharacters(in: .whitespacesAndNewlines)
        let safeValue = (trimmed.isEmpty || trimmed.lowercased() == "nan") ? "Standard" : trimmed
        let adjustable = isInteractive && steps.count > 1
        let activatable = isInteractive && steps.count == 1 && commitsCurrentStep
        return ComposerEffortSliderAccessibility(
            value: safeValue,
            isAdjustable: adjustable,
            isActivatable: activatable
        )
    }

    static func resolve(
        steps: [ReasoningEffortLevel],
        index: Int?,
        isInteractive: Bool,
        commitsCurrentStep: Bool = false
    ) -> ComposerEffortSliderAccessibility {
        resolve(
            effortSteps: steps.map { ComposerEffortStep(id: $0.rawValue.lowercased(), label: $0.rawValue) },
            index: index,
            isInteractive: isInteractive,
            commitsCurrentStep: commitsCurrentStep
        )
    }
}

/// Recessed precision effort slider: a recessed groove, a full-bodied ink fill that reaches the rim at the
/// top stop, crisp dot stops and an elevated thumb (RN `ReasoningStepSlider`, `PHIL-03`).
struct ComposerEffortSlider: View {
    @Environment(\.goatPalette) private var palette
    let steps: [ComposerEffortStep]
    let index: Int?
    let isInteractive: Bool
    let isDimmed: Bool
    /// Commit even the step the thumb already shows (leaving Persistent, or saving a fallback stop).
    let commitsCurrentStep: Bool
    let showsLabels: Bool
    let onPreview: (Int?) -> Void
    let onCommit: (Int) -> Void

    @State private var width: CGFloat = 0
    @State private var dragIndex: Int?
    /// Resets on its own when the system cancels the drag (no `onEnded`), so a stale preview never sticks.
    @GestureState private var isDragging = false

    private static let labelWidth: CGFloat = 64

    private var geometry: ComposerEffortSliderGeometry {
        ComposerEffortSliderGeometry(width: width, stepCount: steps.count)
    }

    private var shown: Int {
        guard !steps.isEmpty else { return 0 }
        let raw = dragIndex ?? index ?? 0
        return min(max(raw, 0), steps.count - 1)
    }

    private var isQuiet: Bool { (isDimmed && dragIndex == nil) || index == nil }

    private var accessibilitySummary: ComposerEffortSliderAccessibility {
        ComposerEffortSliderAccessibility.resolve(
            effortSteps: steps,
            index: index,
            isInteractive: isInteractive,
            commitsCurrentStep: commitsCurrentStep
        )
    }

    @ViewBuilder
    private func applyAdjustableAction<Content: View>(to content: Content) -> some View {
        if accessibilitySummary.isAdjustable {
            content.accessibilityAdjustableAction { direction in
                guard isInteractive, steps.count > 1, let index, steps.indices.contains(index) else { return }
                switch direction {
                case .increment: onCommit(min(steps.count - 1, index + 1))
                case .decrement: onCommit(max(0, index - 1))
                @unknown default: break
                }
            }
        } else if accessibilitySummary.isActivatable {
            content
                .accessibilityAddTraits(.isButton)
                .accessibilityAction {
                    guard isInteractive, let index, steps.indices.contains(index) else { return }
                    onCommit(index)
                }
        } else {
            content
        }
    }

    /// True when the model actually offers reasoning steps (`index != nil`); 0-step models like Replay draw the
    /// quiet empty track without phantom dots or step labels (RN `ReasoningStepSlider.tsx:161-190`).
    private var hasRealSteps: Bool { index != nil && !steps.isEmpty }

    var body: some View {
        VStack(spacing: 2) {
            applyAdjustableAction(
                to: groove
                    .padding(.vertical, 5)
                    .contentShape(Rectangle())
                    .gesture(dragGesture, including: isInteractive ? .all : .none)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel("Reasoning effort")
                    .accessibilityValue(accessibilitySummary.value)
            )
            if showsLabels && hasRealSteps {
                labels
            }
        }
        .opacity(isInteractive ? 1 : 0.6)
        .onChange(of: isDragging) { _, dragging in
            if !dragging && dragIndex != nil {
                dragIndex = nil
                onPreview(nil)
            }
        }
    }

    private var groove: some View {
        ZStack(alignment: .leading) {
            Capsule()
                .fill(palette.recessedTray.color)
                .overlay(
                    // Inner top shade makes the groove read as recessed into the sheet.
                    LinearGradient(
                        colors: [Color.black.opacity(0.08), Color.black.opacity(0)],
                        startPoint: .top,
                        endPoint: .center
                    )
                    .clipShape(Capsule())
                )
                .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
            if width > 0 {
                if !isQuiet {
                    Capsule()
                        .fill(palette.primary.color)
                        .frame(width: geometry.fillWidth(at: shown))
                }
                if hasRealSteps {
                    ForEach(steps.indices, id: \.self) { step in
                        Circle()
                            .fill(dotColor(step))
                            .frame(width: 4, height: 4)
                            .offset(x: geometry.stopCenter(at: step) - 2)
                    }
                }
                Circle()
                    .fill(Color.white)
                    .overlay(Circle().strokeBorder(Color.black.opacity(0.1), lineWidth: GoatTokens.Layout.hairlineWidth))
                    .shadow(color: Color.black.opacity(0.22), radius: 3, x: 0, y: 1.5)
                    .frame(width: ComposerEffortSliderGeometry.thumbSize, height: ComposerEffortSliderGeometry.thumbSize)
                    .offset(x: hasRealSteps ? geometry.thumbLeading(at: shown) : ComposerEffortSliderGeometry.thumbInset)
                    .opacity(isQuiet ? 0.55 : 1)
            }
        }
        .frame(height: ComposerEffortSliderGeometry.trackHeight)
        .background(
            GeometryReader { proxy in
                Color.clear
                    .onAppear { width = proxy.size.width }
                    .onChange(of: proxy.size.width) { _, next in width = next }
            }
        )
        .animation(.snappy(duration: 0.14), value: shown)
        .sensoryFeedback(.selection, trigger: dragIndex) { _, next in next != nil }
    }

    private func dotColor(_ step: Int) -> Color {
        if !isQuiet && step < shown {
            return palette.primaryForeground.color.opacity(0.6)
        }
        return palette.iconMuted.color.opacity(0.7)
    }

    /// RN `shortStepLabel` (`ReasoningStepSlider.tsx:15-23`): under-track labels compact for 5+ steps.
    static func shortStepLabel(_ label: String, stepCount: Int) -> String {
        guard stepCount >= 5 else { return label }
        switch label {
        case "Medium": return "Med"
        case "Extra High": return "Extra"
        case "Minimal": return "Min"
        default: return label
        }
    }

    private var labels: some View {
        ZStack(alignment: .topLeading) {
            if width > 0 {
                ForEach(steps.indices, id: \.self) { step in
                    let active = !isQuiet && step == shown
                    Text(Self.shortStepLabel(steps[step].label, stepCount: steps.count))
                        .font(.system(size: 12, weight: active ? .semibold : .regular))
                        .foregroundStyle(active ? palette.foreground.color : palette.iconMuted.color)
                        .lineLimit(1)
                        .frame(width: Self.labelWidth, alignment: labelAlignment(step))
                        .offset(x: labelLeading(step))
                }
            }
        }
        .frame(maxWidth: .infinity, minHeight: 16, maxHeight: 16, alignment: .topLeading)
        .accessibilityHidden(true)
    }

    private func labelAlignment(_ step: Int) -> Alignment {
        guard steps.count > 1 else { return .center }
        if step == 0 { return .leading }
        if step == steps.count - 1 { return .trailing }
        return .center
    }

    private func labelLeading(_ step: Int) -> CGFloat {
        let centered = geometry.stopCenter(at: step) - Self.labelWidth / 2
        return min(max(0, centered), max(0, width - Self.labelWidth))
    }

    private var dragGesture: some Gesture {
        DragGesture(minimumDistance: 0)
            .updating($isDragging) { _, dragging, _ in dragging = true }
            .onChanged { value in
                guard !ComposerEffortSliderGeometry.isVerticalSwipe(value.translation) else { return }
                guard let next = geometry.index(atX: value.location.x), next != dragIndex else { return }
                dragIndex = next
                onPreview(next)
            }
            .onEnded { value in
                let next = ComposerEffortSliderGeometry.isVerticalSwipe(value.translation)
                    ? nil
                    : geometry.index(atX: value.location.x)
                dragIndex = nil
                onPreview(nil)
                // A dimmed (Persistent) or fallback slider commits even its current step.
                if let next, next != index || commitsCurrentStep {
                    onCommit(next)
                }
            }
    }
}

/// The slider with Persistent's circular `∞` beside it, shared by both stages.
struct ComposerEffortSliderRow: View {
    @Environment(\.goatPalette) private var palette
    @Binding var state: ComposerPickerState
    let showsLabels: Bool
    let onPreview: (Int?) -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            ComposerEffortSlider(
                steps: state.displayedSliderSteps,
                index: state.sliderIndex,
                isInteractive: state.isSliderInteractive,
                isDimmed: state.isSliderDimmed,
                commitsCurrentStep: state.isSliderDimmed || state.isSliderOnFallback,
                showsLabels: showsLabels,
                onPreview: onPreview,
                onCommit: { state.setEffort(index: $0) }
            )
            if state.showsPersistentButton {
                let on = state.isPersistent
                Button {
                    state.togglePersistent()
                } label: {
                    Image(systemName: "infinity")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(on ? palette.primaryForeground.color : palette.icon.color)
                        .frame(width: 34, height: 34)
                        .background(Circle().fill(on ? palette.primary.color : palette.groupedCard.color))
                        .overlay(Circle().strokeBorder(on ? Color.clear : palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Persistent mode")
                .accessibilityValue(on ? "On" : "Off")
                .accessibilityHint("Keeps working on longer tasks in this thread. May use more time and tokens.")
                .accessibilityAddTraits(on ? .isSelected : [])
            }
        }
    }
}
