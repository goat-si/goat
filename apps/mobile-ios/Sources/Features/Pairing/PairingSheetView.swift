import Foundation
import Observation
import SwiftUI

public enum PairingSubmissionState: Sendable, Equatable {
    case idle
    case submitting
    case paired(MachineSummary)
    case failed(String)
}

@Observable
@MainActor
public final class PairingViewModel {
    public let client: any GoatCoreClientProtocol
    public let identity: GoatAppIdentity

    public var pairingLinkText: String = ""
    public var manualCodeText: String = ""
    public private(set) var submissionState: PairingSubmissionState = .idle

    public init(
        client: any GoatCoreClientProtocol,
        identity: GoatAppIdentity = .current()
    ) {
        self.client = client
        self.identity = identity
    }

    public func submitPairingLink() async {
        let trimmed = pairingLinkText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            submissionState = .failed("Paste a pairing link before connecting.")
            return
        }
        await submit(.pairingURI(trimmed))
    }

    public func submitManualCode() async {
        let trimmed = manualCodeText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            submissionState = .failed("Enter a pairing code before connecting.")
            return
        }
        await submit(.manualCode(trimmed))
    }

    private func submit(_ input: PairingMethodInput) async {
        submissionState = .submitting
        do {
            let machine = try await client.pairMachine(input: input)
            submissionState = .paired(machine)
        } catch {
            submissionState = .failed(error.localizedDescription)
        }
    }
}

public struct PairingSheetView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dismiss) private var dismiss
    @Bindable public var viewModel: PairingViewModel
    public let onPaired: () -> Void

    public init(viewModel: PairingViewModel, onPaired: @escaping () -> Void) {
        self.viewModel = viewModel
        self.onPaired = onPaired
    }

    public var body: some View {
        let palette = GoatColorPalette.resolved(for: colorScheme)
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    VStack(alignment: .leading, spacing: 8) {
                        HStack(spacing: 10) {
                            GoatBotGlyphView(
                                size: 28,
                                inkColor: palette.icon.color,
                                eyeColor: palette.card.color
                            )
                            Text("Pair a GOAT 2 host")
                                .font(GoatTokens.Typography.headerTitle)
                                .foregroundStyle(palette.foreground.color)
                        }
                        Text("Connect using a Pen 2 pairing link or manual code. Preview scheme: \(viewModel.identity.urlScheme)://")
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .padding(18)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)

                    VStack(alignment: .leading, spacing: 10) {
                        Text("Paste pairing link")
                            .font(GoatTokens.Typography.sectionTitle)
                            .foregroundStyle(palette.foreground.color)
                        TextField("\(viewModel.identity.urlScheme)://pair/...", text: $viewModel.pairingLinkText)
                            .font(GoatTokens.Typography.mono)
                            .padding(12)
                            .background(palette.groupedCard.color)
                            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                            )
                        Button {
                            Task {
                                await viewModel.submitPairingLink()
                                if case .paired = viewModel.submissionState {
                                    onPaired()
                                    dismiss()
                                }
                            }
                        } label: {
                            Text("Connect via link")
                                .font(GoatTokens.Typography.pill)
                                .foregroundStyle(palette.primaryForeground.color)
                                .frame(maxWidth: .infinity)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .background(palette.primary.color)
                                .clipShape(Capsule())
                        }
                        .buttonStyle(.plain)
                    }
                    .padding(18)
                    .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)

                    VStack(alignment: .leading, spacing: 10) {
                        Text("Manual pairing code")
                            .font(GoatTokens.Typography.sectionTitle)
                            .foregroundStyle(palette.foreground.color)
                        TextField("Enter code", text: $viewModel.manualCodeText)
                            .font(GoatTokens.Typography.mono)
                            .padding(12)
                            .background(palette.groupedCard.color)
                            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                            )
                        Button {
                            Task {
                                await viewModel.submitManualCode()
                                if case .paired = viewModel.submissionState {
                                    onPaired()
                                    dismiss()
                                }
                            }
                        } label: {
                            Text("Connect with code")
                                .font(GoatTokens.Typography.pill)
                                .foregroundStyle(palette.foreground.color)
                                .frame(maxWidth: .infinity)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .background(palette.groupedCard.color)
                                .clipShape(Capsule())
                                .overlay(
                                    Capsule()
                                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                                )
                        }
                        .buttonStyle(.plain)
                    }
                    .padding(18)
                    .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)

                    statusBanner(palette: palette)
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .scrollDismissesKeyboard(.interactively)
            .background(palette.screen.color.ignoresSafeArea())
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") { dismiss() }
                        .foregroundStyle(palette.foreground.color)
                }
            }
        }
    }

    @ViewBuilder
    private func statusBanner(palette: GoatColorPalette) -> some View {
        switch viewModel.submissionState {
        case .idle:
            EmptyView()
        case .submitting:
            HStack(spacing: 10) {
                ProgressView().tint(palette.primary.color)
                Text("Pairing with host...")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .padding(GoatTokens.Layout.cardPadding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette)
        case .paired(let machine):
            HStack(spacing: 8) {
                Circle()
                    .fill(palette.statusOnline.color)
                    .frame(width: 8, height: 8)
                Text("Paired with \(machine.name)")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foreground.color)
            }
            .padding(GoatTokens.Layout.cardPadding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette)
        case .failed(let reason):
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: "exclamationmark.circle")
                    .foregroundStyle(palette.danger.color)
                Text(reason)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
            }
            .padding(GoatTokens.Layout.cardPadding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette)
        }
    }
}
