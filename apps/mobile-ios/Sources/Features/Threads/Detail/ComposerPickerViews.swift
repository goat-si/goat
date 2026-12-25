import SwiftUI

/// Stage 1: the compact effort sheet. Speed and options in the top corners, the effort as the title, the model
/// it applies to (opens Stage 2), the slider with `∞`, and one hairline row of dropdowns (RN `ThreadSettingsTraits`).
struct ComposerEffortStageView: View {
    @Environment(\.goatPalette) private var palette
    @Binding var state: ComposerPickerState
    let onExpand: () -> Void
    @State private var previewIndex: Int?

    private var title: String {
        if let previewIndex, state.displayedSliderSteps.indices.contains(previewIndex) {
            return ComposerPickerL10n.hostLabel(state.displayedSliderSteps[previewIndex].label)
        }
        return state.effortTitle
    }

    var body: some View {
        VStack(spacing: 0) {
            header
                .padding(.horizontal, 12)
                .padding(.top, 14)
            ComposerEffortSliderRow(state: $state, showsLabels: true) { previewIndex = $0 }
                .padding(.horizontal, 16)
                .padding(.top, 12)
            if let note = state.effortUnavailableNote {
                Text(note)
                    .font(.system(size: 13))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity)
                    .padding(.horizontal, 16)
                    .padding(.top, 8)
            }
            Spacer(minLength: 12)
            ComposerPickerFooter(state: $state)
                .padding(.bottom, 4)
        }
    }

    /// The running account, when the provider has more than one.
    private var namedAccount: ComposerProviderAccount? {
        state.selectedAccount.flatMap { state.namesAccount($0) ? $0 : nil }
    }

    private var changeModelLabel: String {
        let label = ComposerPickerL10n.changeModel(ComposerPickerL10n.hostLabel(state.selectedModel?.displayName ?? state.config.modelLabel))
        return namedAccount.map { "\(label), \($0.fullLabel)" } ?? label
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
                    if state.showsDefaultTag(previewIndex: previewIndex) {
                        Text(ComposerPickerL10n.defaultTag())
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
                        ComposerProviderMark(account: state.selectedAccount, size: 15)
                        if let namedAccount {
                            Text(namedAccount.name)
                                .font(.system(size: 14, weight: .medium))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                            Text("·").font(.system(size: 14)).foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
                        }
                        Text(ComposerPickerL10n.hostLabel(state.selectedModel?.displayName ?? state.config.modelLabel))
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
                .accessibilityLabel(changeModelLabel)
            }
            .frame(maxWidth: .infinity)
            optionsCorner
        }
    }

    @ViewBuilder
    private var speedCorner: some View {
        if state.showsSpeedControl {
            ComposerSpeedMenu(state: $state) {
                ComposerSpeedGlyph(level: state.speedLevel, size: 16)
                    .frame(width: ComposerPickerLayout.cornerSlot, height: ComposerPickerLayout.cornerSlot)
                    .background(
                        Circle()
                            .fill(state.speedLevel == .standard ? Color.clear : palette.groupedCard.color)
                            .frame(width: 36, height: 36)
                    )
                    .contentShape(Rectangle())
                    .accessibilityLabel(ComposerPickerL10n.speed(ComposerPickerL10n.hostLabel(state.speedLevel.rawValue.capitalized)))
            }
        } else {
            // Keeps the title centred when the model has no speed choices (PHIL-04).
            Color.clear.frame(width: ComposerPickerLayout.cornerSlot, height: ComposerPickerLayout.cornerSlot)
        }
    }

    @ViewBuilder
    private var optionsCorner: some View {
        if state.showsOptionsCornerMenu {
            ComposerOptionsMenu(state: $state, includesRuntime: true) {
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
                    .accessibilityLabel(ComposerPickerL10n.options())
            }
        } else {
            Color.clear.frame(width: ComposerPickerLayout.cornerSlot, height: ComposerPickerLayout.cornerSlot)
        }
    }
}

/// The two stages inside one sheet body, without presentation modifiers (also used by snapshot tests).
struct ComposerPickerStagesView: View {
    @Environment(\.goatPalette) private var palette
    @Binding var state: ComposerPickerState
    var showsCollapse = true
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
                    onCollapse: showsCollapse ? { withAnimation(.snappy(duration: 0.22)) { state.collapse() } } : nil,
                    onClose: onClose
                )
                .transition(.opacity)
            }
        }
    }
}
