import SwiftUI

// Views of the one-sheet, two-stage composer picker (owner Option A, RN `#6356`).
// State lives in `ComposerPickerState`; these views only render it and forward gestures.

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
    let level: ComposerSpeedLevel
    var size: CGFloat = 16

    var body: some View {
        HStack(spacing: -size / 4) {
            Image(systemName: level == .standard ? "bolt" : "bolt.fill")
            if level == .ultrafast {
                Image(systemName: "bolt.fill")
            }
        }
        .font(.system(size: size, weight: .medium))
        .foregroundStyle(palette.icon.color)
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
        steps: [ReasoningEffortLevel],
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
        let trimmed = steps[index].rawValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let safeValue = (trimmed.isEmpty || trimmed.lowercased() == "nan") ? "Standard" : trimmed
        let adjustable = isInteractive && steps.count > 1
        let activatable = isInteractive && steps.count == 1 && commitsCurrentStep
        return ComposerEffortSliderAccessibility(
            value: safeValue,
            isAdjustable: adjustable,
            isActivatable: activatable
        )
    }
}

/// Recessed precision effort slider: a recessed groove, a full-bodied ink fill that reaches the rim at the
/// top stop, crisp dot stops and an elevated thumb (RN `ReasoningStepSlider`, `PHIL-03`).
struct ComposerEffortSlider: View {
    @Environment(\.goatPalette) private var palette
    let steps: [ReasoningEffortLevel]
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
            steps: steps,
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
            if showsLabels {
                labels
            }
        }
        .opacity(isInteractive ? 1 : 0.5)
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
                        colors: [Color.black.opacity(0.10), Color.black.opacity(0)],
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
                ForEach(steps.indices, id: \.self) { step in
                    Circle()
                        .fill(dotColor(step))
                        .frame(width: 4, height: 4)
                        .offset(x: geometry.stopCenter(at: step) - 2)
                }
                Circle()
                    .fill(Color.white)
                    .overlay(Circle().strokeBorder(Color.black.opacity(0.1), lineWidth: GoatTokens.Layout.hairlineWidth))
                    .shadow(color: Color.black.opacity(0.22), radius: 3, x: 0, y: 1.5)
                    .frame(width: ComposerEffortSliderGeometry.thumbSize, height: ComposerEffortSliderGeometry.thumbSize)
                    .offset(x: geometry.thumbLeading(at: shown))
                    .opacity(isQuiet ? 0.4 : 1)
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

    private var labels: some View {
        ZStack(alignment: .topLeading) {
            if width > 0 {
                ForEach(steps.indices, id: \.self) { step in
                    let active = !isQuiet && step == shown
                    Text(steps[step].rawValue)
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
                steps: state.sliderSteps,
                index: state.sliderIndex,
                isInteractive: state.isSliderInteractive,
                isDimmed: state.isSliderDimmed,
                commitsCurrentStep: state.isSliderDimmed || state.isSliderOnFallback,
                showsLabels: showsLabels,
                onPreview: onPreview,
                onCommit: { state.setEffort(index: $0) }
            )
            if state.showsPersistentButton {
                let on = state.extras.isPersistent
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
            } else {
                // Reserve the slot so the slider keeps its width across models (PHIL-04); silent when unsupported.
                Color.clear
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .accessibilityHidden(true)
            }
        }
    }
}

/// Speed choices as one native menu with two-line rows; the flat menu row marks its choice with `✓` (`PHIL-05`).
struct ComposerSpeedMenu<Label: View>: View {
    @Binding var state: ComposerPickerState
    @ViewBuilder let label: () -> Label

    var body: some View {
        Menu {
            ForEach(state.availableSpeeds) { level in
                Toggle(isOn: Binding(get: { state.extras.speed == level }, set: { if $0 { state.setSpeed(level) } })) {
                    Text(level.rawValue)
                    Text(level.subtitle)
                }
            }
        } label: {
            label()
        }
        .menuOrder(.fixed)
    }
}

/// Execution mode as one native menu with two-line rows; the flat menu row marks its choice with `✓`.
struct ComposerModeMenu<Label: View>: View {
    @Binding var state: ComposerPickerState
    @ViewBuilder let label: () -> Label

    var body: some View {
        Menu {
            ForEach(AgentExecutionMode.allCases) { mode in
                Toggle(isOn: Binding(get: { state.config.mode == mode }, set: { if $0 { state.setMode(mode) } })) {
                    Text(mode.rawValue)
                    Text(mode.subtitle)
                }
            }
        } label: {
            label()
        }
        .menuOrder(.fixed)
    }
}

/// One hairline row of dropdowns: Speed on the left, Mode on the right (`PHIL-05` single grammar).
struct ComposerPickerFooter: View {
    @Environment(\.goatPalette) private var palette
    @Binding var state: ComposerPickerState

    var body: some View {
        HStack(spacing: 8) {
            if state.showsSpeedControl {
                ComposerSpeedMenu(state: $state) {
                    trigger(label: state.extras.speed.rawValue, accessibility: "Speed, \(state.extras.speed.rawValue)") {
                        ComposerSpeedGlyph(level: state.extras.speed, size: 12)
                    }
                }
            }
            Spacer(minLength: 0)
            ComposerModeMenu(state: $state) {
                trigger(label: state.config.mode.rawValue, accessibility: "Mode, \(state.config.mode.rawValue)") {
                    Image(systemName: "checkmark.shield")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                }
            }
        }
        .padding(.horizontal, 8)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .overlay(alignment: .top) {
            Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
        }
    }

    private func trigger<Icon: View>(
        label: String,
        accessibility: String,
        @ViewBuilder icon: () -> Icon
    ) -> some View {
        HStack(spacing: 6) {
            icon()
            Text(label)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
            Image(systemName: "chevron.down")
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(palette.iconMuted.color)
        }
        .padding(.horizontal, 8)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibility)
        .accessibilityAddTraits(.isButton)
    }
}

/// Stage 1: the compact effort sheet. Speed and options in the top corners, the effort as the title, the model
/// it applies to (opens Stage 2), the slider with `∞`, and one hairline row of dropdowns (RN `ThreadSettingsTraits`).
struct ComposerEffortStageView: View {
    @Environment(\.goatPalette) private var palette
    @Binding var state: ComposerPickerState
    let onExpand: () -> Void
    @State private var previewIndex: Int?

    private var title: String {
        if let previewIndex, state.sliderSteps.indices.contains(previewIndex) {
            return state.sliderSteps[previewIndex].rawValue
        }
        return state.effortTitle
    }

    var body: some View {
        VStack(spacing: 0) {
            header
                .padding(.horizontal, 12)
                .padding(.top, 18)
            ComposerEffortSliderRow(state: $state, showsLabels: true) { previewIndex = $0 }
                .padding(.horizontal, 16)
                .padding(.top, 10)
            Text(state.effortUnavailableNote ?? " ")
                .font(.system(size: 12))
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
                .frame(maxWidth: .infinity, minHeight: 16)
                .padding(.horizontal, 16)
                .padding(.top, 4)
                .accessibilityHidden(state.effortUnavailableNote == nil)
            Spacer(minLength: 8)
            ComposerPickerFooter(state: $state)
                .padding(.bottom, 4)
        }
    }

    private var header: some View {
        HStack(alignment: .top, spacing: 0) {
            speedCorner
            VStack(spacing: 2) {
                HStack(spacing: 8) {
                    Text(title)
                        .font(.system(size: 18, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                        .accessibilityAddTraits(.isHeader)
                    if state.showsDefaultTag && previewIndex == nil {
                        Text("Default")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(palette.groupedCard.color))
                    }
                }
                .frame(minHeight: 28)
                Button(action: onExpand) {
                    HStack(spacing: 6) {
                        ComposerProviderMark(providerLabel: state.selectedModel?.providerLabel, size: 15)
                        Text(state.selectedModel?.displayName ?? state.config.modelLabel)
                            .font(.system(size: 14))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                            .truncationMode(.middle)
                        Image(systemName: "chevron.right")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                    }
                    .padding(.horizontal, 8)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Change model, current \(state.selectedModel?.displayName ?? state.config.modelLabel)")
            }
            .frame(maxWidth: .infinity)
            optionsCorner
        }
    }

    @ViewBuilder
    private var speedCorner: some View {
        if state.showsSpeedControl {
            ComposerSpeedMenu(state: $state) {
                ComposerSpeedGlyph(level: state.extras.speed, size: 16)
                    .frame(width: ComposerPickerLayout.cornerSlot, height: ComposerPickerLayout.cornerSlot)
                    .background(
                        Circle()
                            .fill(state.extras.speed == .standard ? Color.clear : palette.groupedCard.color)
                            .frame(width: 36, height: 36)
                    )
                    .contentShape(Rectangle())
                    .accessibilityLabel("Speed, \(state.extras.speed.rawValue)")
            }
        } else {
            // Keeps the title centred when the model has no speed choices (PHIL-04).
            Color.clear.frame(width: ComposerPickerLayout.cornerSlot, height: ComposerPickerLayout.cornerSlot)
        }
    }

    private var optionsCorner: some View {
        ComposerModeMenu(state: $state) {
            Image(systemName: "slider.horizontal.3")
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(palette.icon.color)
                .frame(width: ComposerPickerLayout.cornerSlot, height: ComposerPickerLayout.cornerSlot)
                .overlay(alignment: .topTrailing) {
                    if state.optionsDeviateFromDefault {
                        Circle()
                            .fill(palette.icon.color)
                            .frame(width: 5, height: 5)
                            .offset(x: -9, y: 10)
                    }
                }
                .contentShape(Rectangle())
                .accessibilityLabel("Options, mode \(state.config.mode.rawValue)")
        }
    }
}

/// Stage 2: the same sheet expanded upward. Provider dock, one raised hero card with its own search line and the
/// models, and the effort deck plus dropdowns pinned in the thumb zone (RN `ThreadSettingsModelStage`).
struct ComposerModelStageView: View {
    @Environment(\.goatPalette) private var palette
    @Binding var state: ComposerPickerState
    let onCollapse: () -> Void
    let onClose: () -> Void
    @State private var previewIndex: Int?

    private var deckTitle: String {
        if let previewIndex, state.sliderSteps.indices.contains(previewIndex) {
            return state.sliderSteps[previewIndex].rawValue
        }
        return state.effortTitle
    }

    var body: some View {
        VStack(spacing: 0) {
            topBar
            providerDock
            heroCard
                .padding(.horizontal, 12)
                .padding(.bottom, 8)
            deck
            ComposerPickerFooter(state: $state)
                .padding(.bottom, 4)
        }
    }

    private var topBar: some View {
        HStack(spacing: 0) {
            iconButton("chevron.down", label: "Back to effort", action: onCollapse)
            Text("Model & Effort")
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
                .frame(maxWidth: .infinity)
                .accessibilityAddTraits(.isHeader)
            iconButton("xmark", label: "Close", action: onClose)
        }
        .padding(.horizontal, 8)
        .padding(.top, 14)
        .padding(.bottom, 2)
    }

    private func iconButton(_ symbol: String, label: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(palette.icon.color)
                .frame(width: ComposerPickerLayout.cornerSlot, height: ComposerPickerLayout.cornerSlot)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }

    private var providerDock: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 4) {
                ForEach(state.dockTabs, id: \.self) { tab in
                    dockTab(tab)
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 8)
        }
        .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
    }

    private func dockTab(_ tab: ComposerProviderTab) -> some View {
        let active = tab == state.activeTab
        return Button {
            state.selectTab(tab)
        } label: {
            HStack(spacing: 6) {
                switch tab {
                case .favorites:
                    Image(systemName: active ? "star.fill" : "star")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(active ? palette.icon.color : palette.iconMuted.color)
                case .provider(let provider):
                    ComposerProviderMark(providerLabel: provider, size: 14)
                    Text(provider)
                        .font(.system(size: 14, weight: active ? .semibold : .medium))
                        .foregroundStyle(active ? palette.foreground.color : palette.foregroundMuted.color)
                }
            }
            .padding(.horizontal, 12)
            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
            .background(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .fill(active ? palette.card.color : Color.clear)
                    .shadow(color: Color.black.opacity(active ? 0.08 : 0), radius: 4, x: 0, y: 1)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(active ? palette.border.color : Color.clear, lineWidth: GoatTokens.Layout.hairlineWidth)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(tabLabel(tab))
        .accessibilityAddTraits(active ? [.isSelected, .isButton] : .isButton)
    }

    private func tabLabel(_ tab: ComposerProviderTab) -> String {
        switch tab {
        case .favorites: return "Favorites"
        case .provider(let provider): return provider
        }
    }

    private var heroCard: some View {
        VStack(spacing: 0) {
            searchLine
            if state.visibleModels.isEmpty {
                Text(state.emptyStateText)
                    .font(.system(size: 14))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .padding(.vertical, 40)
            } else {
                ScrollViewReader { proxy in
                    ScrollView {
                        LazyVStack(spacing: 0) {
                            ForEach(state.visibleModels) { model in
                                modelRow(model).id(model.id)
                            }
                        }
                        .padding(6)
                    }
                    .scrollDismissesKeyboard(.interactively)
                    .onAppear { proxy.scrollTo(state.config.modelID, anchor: .center) }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: ComposerPickerLayout.heroCardRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: ComposerPickerLayout.heroCardRadius, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .shadow(color: Color.black.opacity(0.06), radius: 10, x: 0, y: 4)
    }

    private var searchLine: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
            TextField(state.searchPlaceholder, text: $state.searchQuery)
                .font(.system(size: 16))
                .foregroundStyle(palette.foreground.color)
                .autocorrectionDisabled()
                #if os(iOS)
                .textInputAutocapitalization(.never)
                #endif
                .submitLabel(.search)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            if !state.searchQuery.isEmpty {
                Button {
                    state.searchQuery = ""
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 16))
                        .foregroundStyle(palette.iconMuted.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear model search")
            }
        }
        .padding(.leading, 14)
        .padding(.trailing, 4)
        .overlay(alignment: .bottom) {
            Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
        }
    }

    private func modelRow(_ model: ComposerModelOption) -> some View {
        let selected = state.isSelected(model)
        let favorite = state.isFavorite(model)
        return HStack(spacing: 0) {
            Button {
                state.selectModel(id: model.id)
            } label: {
                HStack(spacing: 8) {
                    if state.activeTab == .favorites {
                        ComposerProviderMark(providerLabel: model.providerLabel, size: 15)
                    }
                    Text(model.displayName)
                        .font(.system(size: 15, weight: selected ? .semibold : .medium))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    if state.isDefaultModel(model) {
                        Text("Default")
                            .font(.system(size: 12))
                            .foregroundStyle(selected ? palette.foregroundMuted.color : palette.iconMuted.color)
                    }
                    Spacer(minLength: 0)
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(
                [model.displayName, model.providerLabel, state.isDefaultModel(model) ? "Default" : nil]
                    .compactMap { $0 }
                    .joined(separator: ", ")
            )
            .accessibilityAddTraits(selected ? .isSelected : [])
            Button {
                state.toggleFavorite(modelID: model.id)
            } label: {
                Image(systemName: favorite ? "star.fill" : "star")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(favorite ? palette.icon.color : palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(favorite ? "Remove from" : "Add to") favorites: \(model.providerLabel), \(model.displayName)")
        }
        .padding(.leading, 12)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(selected ? palette.rowSelected.color : Color.clear)
        )
    }

    private var deck: some View {
        VStack(spacing: 4) {
            HStack(spacing: 12) {
                Text(state.selectedModel?.displayName ?? state.config.modelLabel)
                    .font(.system(size: 12))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                Spacer(minLength: 0)
                Text(deckTitle)
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
            }
            ComposerEffortSliderRow(state: $state, showsLabels: false) { previewIndex = $0 }
        }
        .padding(.horizontal, 16)
        .padding(.top, 10)
        .padding(.bottom, 4)
        .overlay(alignment: .top) {
            Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
        }
    }
}

/// The two stages inside one sheet body, without presentation modifiers (also used by snapshot tests).
struct ComposerPickerStagesView: View {
    @Environment(\.goatPalette) private var palette
    @Binding var state: ComposerPickerState
    let onClose: () -> Void

    var body: some View {
        ZStack {
            palette.sheet.color.ignoresSafeArea()
            switch state.stage {
            case .effort:
                ComposerEffortStageView(state: $state) {
                    withAnimation(.snappy(duration: 0.22)) { state.expand() }
                }
                .transition(.opacity)
            case .models:
                ComposerModelStageView(
                    state: $state,
                    onCollapse: { withAnimation(.snappy(duration: 0.22)) { state.collapse() } },
                    onClose: onClose
                )
                .transition(.opacity)
            }
        }
    }
}
