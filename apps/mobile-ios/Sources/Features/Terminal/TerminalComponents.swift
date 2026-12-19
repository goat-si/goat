import SwiftUI

struct TerminalSessionTabsBar: View {
    @Environment(\.goatPalette) private var palette
    let sessions: [TerminalSessionItem]
    let activeSessionID: String?
    let onSelect: (String) -> Void
    let onCreate: () -> Void

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(sessions) { session in
                    let isSelected = session.sessionID == activeSessionID
                    Button {
                        onSelect(session.sessionID)
                    } label: {
                        HStack(spacing: 6) {
                            Circle()
                                .fill(statusColor(session.status))
                                .frame(width: 7, height: 7)
                            Text(session.metadata.title)
                                .font(GoatTokens.Typography.pill)
                                .lineLimit(1)
                        }
                        .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foreground.color)
                        .padding(.horizontal, 12)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(isSelected ? palette.primary.color : palette.groupedCard.color)
                        .clipShape(Capsule())
                        .overlay(
                            Capsule()
                                .strokeBorder(isSelected ? Color.clear : palette.border.color, lineWidth: 1)
                        )
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(isSelected ? .isSelected : [])
                }

                Button(action: onCreate) {
                    Image(systemName: "plus")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 38, height: 38)
                        .background(palette.groupedCard.color)
                        .clipShape(Circle())
                        .overlay(Circle().strokeBorder(palette.border.color, lineWidth: 1))
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("New terminal session")
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.vertical, 6)
        }
    }

    private func statusColor(_ status: TerminalStatus) -> Color {
        switch status {
        case .running, .starting: return palette.statusOnline.color
        case .reconnecting: return palette.warning.color
        case .error, .closed: return palette.danger.color
        case .exited: return palette.foregroundMuted.color
        }
    }
}

struct TerminalViewportView: View {
    @Environment(\.goatPalette) private var palette
    let session: TerminalSessionItem

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Text(session.cwd)
                    .font(GoatTokens.Typography.mono)
                    .foregroundStyle(palette.terminalMuted.color)
                    .lineLimit(1)
                    .truncationMode(.head)
                Spacer()
                Text("\(session.dimensions.cols)×\(session.dimensions.rows) · \(session.outputLines.count)/\(session.metadata.scrollbackLimit)")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.terminalMuted.color)
                    .goatTabularDigits()
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(palette.terminalCanvas.color)

            Divider().overlay(palette.border.color.opacity(0.5))

            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 3) {
                        if session.outputLines.isEmpty {
                            Text("Scrollback cleared. Enter a command below.")
                                .font(GoatTokens.Typography.mono)
                                .foregroundStyle(palette.terminalMuted.color)
                        } else {
                            ForEach(session.outputLines) { line in
                                ansiText(for: line.text)
                                    .font(GoatTokens.Typography.mono)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .id(line.id)
                            }
                        }
                    }
                    .padding(12)
                }
                .background(palette.terminalCanvas.color)
                .onChange(of: session.outputLines.last?.id) { _, lastID in
                    if let lastID {
                        proxy.scrollTo(lastID, anchor: .bottom)
                    }
                }
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private func ansiText(for raw: String) -> Text {
        let spans = TerminalAnsiParser.parse(raw)
        var attributed = AttributedString()
        for span in spans {
            var part = AttributedString(span.text)
            part.foregroundColor = spanColor(span.color)
            if span.isBold {
                part.inlinePresentationIntent = .stronglyEmphasized
            }
            attributed.append(part)
        }
        return Text(attributed)
    }

    private func spanColor(_ color: TerminalAnsiColor) -> Color {
        switch color {
        case .standard: return palette.terminalForeground.color
        case .muted: return palette.terminalMuted.color
        case .red: return GoatHexColor(hex: 0xF87171).color
        case .green: return GoatHexColor(hex: 0x34D399).color
        case .yellow: return GoatHexColor(hex: 0xFBBF24).color
        case .blue: return GoatHexColor(hex: 0x60A5FA).color
        case .magenta: return GoatHexColor(hex: 0xA78BFA).color
        case .cyan: return GoatHexColor(hex: 0x38BDF8).color
        }
    }
}

struct TerminalQuickKeysBar: View {
    @Environment(\.goatPalette) private var palette
    let isDisabled: Bool
    let onSendKey: (TerminalQuickKey) -> Void

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(TerminalQuickKey.allCases) { key in
                    Button {
                        onSendKey(key)
                    } label: {
                        Text(key.rawValue)
                            .font(GoatTokens.Typography.mono)
                            .foregroundStyle(palette.foreground.color)
                            .padding(.horizontal, 11)
                            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(palette.groupedCard.color)
                            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 10, style: .continuous)
                                    .strokeBorder(palette.border.color, lineWidth: 1)
                            )
                    }
                    .buttonStyle(.plain)
                    .disabled(isDisabled)
                    .opacity(isDisabled ? 0.45 : 1.0)
                }
            }
        }
    }
}
