import SwiftUI

/// Rounded pill used across the pairing cards (RN ScanActionPill / ActionButton / ManualSubmitButton).
struct PairingPillButton: View {
    enum Tone { case primary, secondary }

    @Environment(\.goatPalette) private var palette
    let title: String
    var systemImage: String?
    var tone: Tone = .secondary
    var isDisabled = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                if let systemImage {
                    Image(systemName: systemImage).font(.footnote)
                }
                Text(title).font(.subheadline.weight(.medium))
            }
            .foregroundStyle(tone == .primary ? palette.primaryForeground.color : palette.foreground.color)
            .padding(.horizontal, 16)
            .frame(minHeight: 44)
            .background(
                Capsule().fill(
                    tone == .primary
                        ? palette.foreground.color
                        : (RNWorkspaceSurfaces.isDark(palette) ? palette.recessedTray.color : palette.groupedCard.color)
                )
            )
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
        .opacity(isDisabled ? 0.5 : 1)
        .accessibilityLabel(title)
    }
}

/// Opaque grouped card used by every pairing section (RN `rounded-[26px] border-continuous bg-grouped-card`).
struct PairingCardBackground: ViewModifier {
    @Environment(\.goatPalette) private var palette
    var padding: CGFloat = 20

    func body(content: Content) -> some View {
        content
            .padding(padding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 26, style: .continuous).fill(RNWorkspaceSurfaces.cardAlt(for: palette)))
    }
}

/// Camera-first scan card (RN PairingScanCard.tsx:101-323).
struct PairingScanCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var viewModel: PairingViewModel
    let onOpenSettings: () -> Void
    /// Where the card is, without the paste button below it.
    var onPlace: (PairingGuideFace.Place) -> Void = { _ in }
    @Environment(\.dynamicTypeSize) private var textSize
    @State private var torchOn = false

    private static let reticleSize: CGFloat = 148
    private static let reticleTop: CGFloat = 28
    private static let cardMinHeight: CGFloat = 240

    var body: some View {
        Group {
            if !viewModel.cameraAvailable {
                noticeCard(
                    symbol: "qrcode.viewfinder",
                    title: localized("Camera unavailable on this device"),
                    message: localized("Paste a pairing link copied from GOAT Desktop, or enter it manually below."),
                    showsOpenSettings: false,
                    pastePrimary: true
                )
            } else if viewModel.cameraPermission == .denied || viewModel.cameraPermission == .restricted {
                let restricted = viewModel.cameraPermission == .restricted
                noticeCard(
                    symbol: "exclamationmark.circle",
                    title: restricted ? localized("Camera access is restricted") : localized("Camera access is turned off"),
                    message: restricted
                        ? localized("Camera access is restricted by device policy. Paste a pairing link copied from GOAT Desktop instead.")
                        : localized("Enable camera access in Settings to scan QR codes, or paste a pairing link instead."),
                    showsOpenSettings: !restricted,
                    pastePrimary: restricted
                )
            } else {
                VStack(alignment: .leading, spacing: 12) {
                    if viewModel.isCameraActive {
                        liveCamera
                            // Where the card is without the camera, so a scan that starts or ends changes nothing above it.
                            .background(alignment: .top) { tapToScan.fixedSize(horizontal: false, vertical: true).hidden() }
                    } else {
                        tapToScan
                        pasteButton(tone: .secondary)
                            .padding(.horizontal, 4)
                    }
                }
            }
        }
        .onChange(of: viewModel.isCameraActive) { _, active in
            if !active { torchOn = false }
        }
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private func localized(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: effectiveLocale) }

    private var pasteTitle: String {
        viewModel.pastingClipboard
            ? localized("Reading clipboard…")
            : GoatL10n.string(.pairingPasteLink, locale: effectiveLocale)
    }

    private func pasteButton(tone: PairingPillButton.Tone) -> some View {
        PairingPillButton(
            title: pasteTitle,
            systemImage: "doc.on.clipboard",
            tone: tone,
            isDisabled: viewModel.actionsDisabled || viewModel.pastingClipboard
        ) {
            Task { await viewModel.pastePairingLink() }
        }
    }

    private func noticeCard(symbol: String, title: String, message: String, showsOpenSettings: Bool, pastePrimary: Bool) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: symbol)
                    .font(.title3)
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: 44, height: 44)
                    .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(palette.card.color))
                VStack(alignment: .leading, spacing: 4) {
                    Text(title)
                        .font(.callout.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text(message)
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            PairingFlowLayout(spacing: 8) {
                if showsOpenSettings {
                    PairingPillButton(
                        title: GoatL10n.string(.paletteOpenSettings, locale: effectiveLocale),
                        systemImage: "gearshape",
                        tone: .primary,
                        action: onOpenSettings
                    )
                }
                pasteButton(tone: pastePrimary ? .primary : .secondary)
                PairingPillButton(title: localized("Enter link manually"), systemImage: "keyboard", isDisabled: viewModel.actionsDisabled) {
                    viewModel.enterManual()
                }
            }
        }
        .modifier(PairingCardBackground())
        .accessibilityElement(children: .contain)
        .modifier(PairingCardPlace(text: textSize, onChange: onPlace))
    }

    private var tapToScan: some View {
        Button {
            Task { await viewModel.scanPressed() }
        } label: {
            VStack(spacing: 14) {
                VStack(spacing: 8) {
                    Image(systemName: "qrcode.viewfinder")
                        .font(.system(size: 44, weight: .light))
                        .foregroundStyle(palette.iconMuted.color)
                    Text(localized("Tap to scan"))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color.opacity(0.8))
                }
                .frame(minWidth: Self.reticleSize, minHeight: Self.reticleSize)
                .padding(.horizontal, 16)
                .background(RoundedRectangle(cornerRadius: 26, style: .continuous).fill(palette.card.color))
                .overlay(
                    RoundedRectangle(cornerRadius: 26, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                )
                Text(GoatL10n.string(.adaptiveScanQrCode, locale: effectiveLocale))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity, minHeight: Self.cardMinHeight)
            .modifier(PairingCardBackground(padding: 24))
            .contentShape(RoundedRectangle(cornerRadius: 26, style: .continuous))
        }
        .buttonStyle(.plain)
        .disabled(viewModel.actionsDisabled)
        .modifier(PairingCardPlace(text: textSize, onChange: onPlace))
        .accessibilityLabel(GoatL10n.string(.adaptiveScanQrCode, locale: effectiveLocale))
        .accessibilityHint(localized("Opens the camera to scan a pairing QR code from GOAT Desktop."))
    }

    private var liveCamera: some View {
        ZStack(alignment: .top) {
            LiveQRScannerView(isRunning: viewModel.isCameraActive, torchOn: torchOn) { raw in
                Task { await viewModel.handleScan(raw) }
            }
            PairingFrostedCutout(reticleSize: Self.reticleSize, reticleTop: Self.reticleTop)
                .allowsHitTesting(false)
            VStack(spacing: 12) {
                RoundedRectangle(cornerRadius: 26, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    .frame(width: Self.reticleSize, height: Self.reticleSize)
                    .padding(.top, Self.reticleTop)
                Text(localized("Point camera at the QR code on GOAT Desktop"))
                    .font(.subheadline)
                    .foregroundStyle(palette.foreground.color)
                    .multilineTextAlignment(.center)
                    .padding(.horizontal, 16)
                Spacer(minLength: 0)
                PairingFlowLayout(spacing: 8, alignment: .center) {
                    PairingPillButton(title: localized("Cancel scan"), systemImage: "xmark") { viewModel.cancelScan() }
                    PairingPillButton(
                        title: torchOn ? localized("Turn off flashlight") : localized("Turn on flashlight"),
                        systemImage: torchOn ? "flashlight.off.fill" : "flashlight.on.fill"
                    ) { torchOn.toggle() }
                    pasteButton(tone: .secondary)
                }
                .padding(.horizontal, 16)
                .padding(.bottom, 16)
            }
        }
        .frame(maxWidth: .infinity, minHeight: Self.cardMinHeight + 36)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: 26, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 26, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
    }
}

/// Tells a new place or text size of a card, always as a pair of one layout.
private struct PairingCardPlace: ViewModifier {
    let text: DynamicTypeSize
    let onChange: (PairingGuideFace.Place) -> Void

    func body(content: Content) -> some View {
        content.onGeometryChange(for: PairingGuideFace.Place.self) { [text] in
            let frame = $0.frame(in: .named(AddEnvironmentContent.ways))
            return .init(end: frame.maxY, width: frame.width, text: text)
        } action: { onChange($0) }
    }
}

/// Frosted layer over the camera with a clear rounded window for the QR code (RN FrostedCutout).
struct PairingFrostedCutout: View {
    @Environment(\.goatPalette) private var palette
    let reticleSize: CGFloat
    let reticleTop: CGFloat

    var body: some View {
        Rectangle()
            .fill(.ultraThinMaterial)
            .overlay(palette.groupedCard.color.opacity(0.35))
            .mask {
                ZStack(alignment: .top) {
                    Rectangle()
                    RoundedRectangle(cornerRadius: 26, style: .continuous)
                        .frame(width: reticleSize, height: reticleSize)
                        .padding(.top, reticleTop)
                        .blendMode(.destinationOut)
                }
                .compositingGroup()
            }
    }
}

/// Wrapping row for pills (RN `flex-row flex-wrap gap-2`).
struct PairingFlowLayout: Layout {
    var spacing: CGFloat = 8
    var alignment: HorizontalAlignment = .leading

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let rows = arrange(width: proposal.width ?? .infinity, subviews: subviews)
        let height = rows.reduce(0) { $0 + $1.height } + spacing * CGFloat(max(0, rows.count - 1))
        let width = rows.map(\.width).max() ?? 0
        return CGSize(width: proposal.width ?? width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for row in arrange(width: bounds.width, subviews: subviews) {
            var x = alignment == .center ? bounds.minX + (bounds.width - row.width) / 2 : bounds.minX
            for index in row.indices {
                let size = subviews[index].sizeThatFits(.unspecified)
                subviews[index].place(at: CGPoint(x: x, y: y + (row.height - size.height) / 2), proposal: ProposedViewSize(size))
                x += size.width + spacing
            }
            y += row.height + spacing
        }
    }

    private struct Row { var indices: [Int] = []; var width: CGFloat = 0; var height: CGFloat = 0 }

    private func arrange(width: CGFloat, subviews: Subviews) -> [Row] {
        var rows: [Row] = []
        var current = Row()
        for index in subviews.indices {
            let size = subviews[index].sizeThatFits(.unspecified)
            let needed = current.indices.isEmpty ? size.width : current.width + spacing + size.width
            if needed > width && !current.indices.isEmpty {
                rows.append(current)
                current = Row()
            }
            current.width = current.indices.isEmpty ? size.width : current.width + spacing + size.width
            current.height = max(current.height, size.height)
            current.indices.append(index)
        }
        if !current.indices.isEmpty { rows.append(current) }
        return rows
    }
}
