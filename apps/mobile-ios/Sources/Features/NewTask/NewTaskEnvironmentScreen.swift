import SwiftUI

/// Paired-machine picker for an active new-thread draft (RN `NewTaskEnvironmentPickerRouteScreen`).
public struct NewTaskEnvironmentScreen: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Bindable private var flow: NewTaskFlowStore
    private let onBack: () -> Void

    @State private var switchingToEnvironmentId: String?

    public init(
        flow: NewTaskFlowStore,
        onBack: @escaping () -> Void
    ) {
        self.flow = flow
        self.onBack = onBack
    }

    private var rows: [NewTaskEnvironmentPickerRow] {
        NewTaskEnvironmentPickerModel.buildRows(
            context: flow.context,
            activeRecord: flow.activeRecord,
            switchingToEnvironmentId: switchingToEnvironmentId
        )
    }

    private var flowAlertPresented: Binding<Bool> {
        Binding(
            get: { flow.alert != nil },
            set: { presented in
                if !presented { flow.alert = nil }
            }
        )
    }

    public var body: some View {
        let currentRows = rows
        ScrollView {
            VStack(spacing: GoatTokens.Layout.sectionSpacing) {
                if currentRows.isEmpty {
                    emptyView
                } else {
                    VStack(spacing: 0) {
                        ForEach(Array(currentRows.enumerated()), id: \.element.id) { index, row in
                            if index > 0 {
                                Rectangle()
                                    .fill(palette.hairlineColor)
                                    .frame(height: GoatTokens.Layout.hairlineWidth)
                            }
                            environmentRow(row)
                        }
                    }
                    .background(palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.top, 16)
            .padding(.bottom, 24)
        }
        .scrollIndicators(.hidden)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle("Environment")
        .task {
            await flow.reloadIfNeeded()
        }
        .alert(flow.alert?.title ?? "", isPresented: flowAlertPresented) {
            Button("OK", role: .cancel) { flow.alert = nil }
        } message: {
            if let message = flow.alert?.message {
                Text(message)
            }
        }
    }

    private func environmentRow(_ row: NewTaskEnvironmentPickerRow) -> some View {
        Button {
            select(row)
        } label: {
            HStack(spacing: 12) {
                Image(systemName: row.symbolName)
                    .font(.system(size: 18, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: 24, height: 24)
                    .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: 4) {
                    Text(row.label)
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)

                    HStack(spacing: 6) {
                        Circle()
                            .fill(statusDotColor(for: row.status))
                            .frame(width: 6, height: 6)
                            .accessibilityHidden(true)
                        Text(row.statusLabel)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                if row.isSwitching {
                    ProgressView()
                        .controlSize(.small)
                } else if row.isSelected {
                    Image(systemName: "checkmark")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .frame(minHeight: 64)
            .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(row.isDisabled)
        .accessibilityLabel("\(row.label), \(row.statusLabel)")
        .accessibilityAddTraits(row.isSelected ? [.isButton, .isSelected] : [.isButton])
    }

    private var emptyView: some View {
        VStack(spacing: 12) {
            if flow.isLoadingContext {
                ProgressView()
                    .tint(palette.iconMuted.color)
                Text("Loading environments")
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else {
                Text(flow.contextLoadError ?? "No environments available")
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 24)
        .padding(.vertical, 32)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
    }

    private func statusDotColor(for status: NewTaskEnvironmentStatus) -> Color {
        switch status {
        case .online:
            return palette.statusOnline.color
        case .connecting:
            return palette.attention.color
        case .offline, .switchedOff, .updateNeeded:
            return palette.iconMuted.color
        }
    }

    private func select(_ row: NewTaskEnvironmentPickerRow) {
        guard switchingToEnvironmentId == nil else { return }
        haptics?.selectionTick()
        switchingToEnvironmentId = row.id
        Task {
            defer { switchingToEnvironmentId = nil }
            let switched = await flow.selectEnvironment(environmentId: row.id)
            if switched {
                onBack()
            }
        }
    }
}
