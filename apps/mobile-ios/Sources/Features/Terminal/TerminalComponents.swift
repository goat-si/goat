import SwiftUI

/// Tokenized terminal-surface palette extensions (kept scoped to TerminalComponents to avoid modifying GoatTokens.swift).
public extension GoatColorPalette {
    /// Internal dark hairline border inside the `#181818`/`#141414` terminal canvas in both Light & Dark modes.
    var terminalBorder: GoatHexColor { GoatHexColor(hex: 0x2F2F2F) }

    /// WCAG AA verified ANSI palette tokens on the dark terminal canvas (`>= 4.5:1` on both `#181818` and `#141414`).
    var terminalAnsiRed: GoatHexColor { GoatHexColor(hex: 0xF87171) }
    var terminalAnsiGreen: GoatHexColor { GoatHexColor(hex: 0x34D399) }
    var terminalAnsiYellow: GoatHexColor { GoatHexColor(hex: 0xFBBF24) }
    var terminalAnsiBlue: GoatHexColor { GoatHexColor(hex: 0x60A5FA) }
    var terminalAnsiMagenta: GoatHexColor { GoatHexColor(hex: 0xA78BFA) }
    var terminalAnsiCyan: GoatHexColor { GoatHexColor(hex: 0x38BDF8) }

    /// High-contrast tab status indicator token respecting `PHIL-02` (default healthy states are silent -> `nil`)
    /// and WCAG 2.2 AA (`>= 4.5:1`) on both selected (`primary`) and unselected (`groupedCard`) tab surfaces.
    func terminalTabStatusIndicatorColor(for status: TerminalStatus, isSelected: Bool) -> GoatHexColor? {
        switch status {
        case .running, .starting:
            return nil
        case .reconnecting:
            if isSelected {
                return primary.relativeLuminance > 0.5
                    ? GoatHexColor(hex: 0x9A4708)
                    : GoatHexColor(hex: 0xFCD34D)
            }
            return warning
        case .error, .closed:
            if isSelected {
                return primary.relativeLuminance > 0.5
                    ? GoatHexColor(hex: 0xB51D2B)
                    : GoatHexColor(hex: 0xFF7B86)
            }
            return danger
        case .exited:
            return isSelected ? primaryForeground : foregroundMuted
        }
    }
}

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
                    let indicatorColor = palette.terminalTabStatusIndicatorColor(
                        for: session.status,
                        isSelected: isSelected
                    )
                    Button {
                        onSelect(session.sessionID)
                    } label: {
                        HStack(spacing: 6) {
                            if let indicatorColor, let symbol = abnormalSymbol(for: session.status) {
                                Image(systemName: symbol)
                                    .font(.system(size: 11, weight: .semibold))
                                    .foregroundStyle(indicatorColor.color)
                            }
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
                                .strokeBorder(isSelected ? Color.clear : palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(tabAccessibilityLabel(for: session))
                    .accessibilityAddTraits(isSelected ? .isSelected : [])
                }

                Button(action: onCreate) {
                    Image(systemName: "plus")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 38, height: 38)
                        .background(palette.groupedCard.color)
                        .clipShape(Circle())
                        .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("New terminal session")
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.vertical, 6)
        }
    }

    private func abnormalSymbol(for status: TerminalStatus) -> String? {
        switch status {
        case .running, .starting: return nil
        case .reconnecting: return "wifi.slash"
        case .error, .closed: return "exclamationmark.triangle.fill"
        case .exited: return "stop.circle"
        }
    }

    private func tabAccessibilityLabel(for session: TerminalSessionItem) -> String {
        if session.status == .running || session.status == .starting {
            return session.metadata.title
        }
        return "\(session.metadata.title), \(session.status.label)"
    }
}

struct TerminalViewportView: View {
    @Environment(\.goatPalette) private var palette
    let session: TerminalSessionItem
    let ansiCache: TerminalAnsiParseCache
    let isLineWrappingEnabled: Bool
    let userInputSequence: UInt64
    let onToggleLineWrapping: () -> Void
    let onCopyAll: () -> Void
    let onCopyLine: (TerminalOutputLine) -> Void

    @State private var autoScroll = TerminalAutoScrollState()
    @State private var viewportWidth: CGFloat = 0

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 6) {
                VStack(alignment: .leading, spacing: 1) {
                    Text(session.cwd)
                        .font(GoatTokens.Typography.mono)
                        .foregroundStyle(palette.terminalForeground.color)
                        .lineLimit(1)
                        .truncationMode(.head)
                    Text("\(session.dimensions.cols)×\(session.dimensions.rows) · \(session.outputLines.count)/\(session.metadata.scrollbackLimit)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.terminalMuted.color)
                        .goatTabularDigits()
                }
                Spacer(minLength: 4)

                Button(action: onToggleLineWrapping) {
                    Image(systemName: isLineWrappingEnabled ? "text.alignleft" : "arrow.left.and.right")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.terminalMuted.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel(isLineWrappingEnabled ? "Disable line wrapping" : "Enable line wrapping")

                Button(action: onCopyAll) {
                    Image(systemName: "doc.on.doc")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(session.outputLines.isEmpty ? palette.terminalMuted.color.opacity(0.45) : palette.terminalMuted.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .disabled(session.outputLines.isEmpty)
                .accessibilityLabel("Copy terminal output")
            }
            .padding(.leading, 12)
            .padding(.trailing, 4)
            .padding(.vertical, 4)
            .background(palette.terminalCanvas.color)

            Rectangle()
                .fill(palette.terminalBorder.color)
                .frame(height: GoatTokens.Layout.borderWidth)

            ScrollViewReader { proxy in
                ZStack(alignment: .bottomTrailing) {
                    ScrollView(.vertical) {
                        if isLineWrappingEnabled {
                            linesStack
                                .padding(12)
                        } else {
                            ScrollView(.horizontal, showsIndicators: true) {
                                linesStack
                                    .frame(minWidth: max(0, viewportWidth - 24), alignment: .leading)
                                    .padding(12)
                            }
                        }
                    }
                    .background(palette.terminalCanvas.color)
                    .background(
                        GeometryReader { geo in
                            Color.clear
                                .onAppear { viewportWidth = geo.size.width }
                                .onChange(of: geo.size.width) { _, newWidth in
                                    if viewportWidth != newWidth {
                                        viewportWidth = newWidth
                                    }
                                }
                        }
                    )
                    .onChange(of: session.outputLines.last?.id) { _, lastID in
                        if let lastID, autoScroll.didReceiveNewOutput() {
                            proxy.scrollTo(lastID, anchor: .bottom)
                        }
                    }
                    .onChange(of: userInputSequence) { _, _ in
                        if autoScroll.didSendUserInput(), let lastID = session.outputLines.last?.id {
                            proxy.scrollTo(lastID, anchor: .bottom)
                        }
                    }

                    if !autoScroll.isFollowingBottom && !session.outputLines.isEmpty {
                        Button {
                            autoScroll.reachedBottom()
                            if let lastID = session.outputLines.last?.id {
                                withAnimation(.easeOut(duration: 0.15)) {
                                    proxy.scrollTo(lastID, anchor: .bottom)
                                }
                            }
                        } label: {
                            HStack(spacing: 5) {
                                Image(systemName: "arrow.down.to.line")
                                    .font(.system(size: 12, weight: .semibold))
                                Text("Bottom")
                                    .font(GoatTokens.Typography.badge)
                            }
                            .foregroundStyle(palette.terminalForeground.color)
                            .padding(.horizontal, 12)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(palette.terminalCanvas.color)
                            .clipShape(Capsule())
                            .overlay(
                                Capsule()
                                    .strokeBorder(palette.terminalBorder.color, lineWidth: GoatTokens.Layout.borderWidth)
                            )
                        }
                        .buttonStyle(.plain)
                        .padding(10)
                        .accessibilityLabel("Jump to bottom of terminal output")
                    }
                }
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.terminalBorder.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private var linesStack: some View {
        LazyVStack(alignment: .leading, spacing: 3) {
            if session.outputLines.isEmpty {
                Text("Scrollback cleared. Enter a command below.")
                    .font(GoatTokens.Typography.mono)
                    .foregroundStyle(palette.terminalMuted.color)
            } else {
                ForEach(session.outputLines) { line in
                    ansiText(for: line)
                        .font(GoatTokens.Typography.mono)
                        .fixedSize(horizontal: !isLineWrappingEnabled, vertical: false)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contextMenu {
                            Button {
                                onCopyLine(line)
                            } label: {
                                Label("Copy line", systemImage: "doc.on.doc")
                            }
                        }
                        .id(line.id)
                }

                Color.clear
                    .frame(height: 1)
                    .id("__terminal-bottom-sentinel__")
                    .onAppear { autoScroll.reachedBottom() }
                    .onDisappear { autoScroll.userScrolledAway() }
            }
        }
    }

    private func ansiText(for line: TerminalOutputLine) -> Text {
        let spans = ansiCache.spans(for: line)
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
        case .red: return palette.terminalAnsiRed.color
        case .green: return palette.terminalAnsiGreen.color
        case .yellow: return palette.terminalAnsiYellow.color
        case .blue: return palette.terminalAnsiBlue.color
        case .magenta: return palette.terminalAnsiMagenta.color
        case .cyan: return palette.terminalAnsiCyan.color
        }
    }
}

struct TerminalQuickKeysBar: View {
    @Environment(\.goatPalette) private var palette
    let isDisabled: Bool
    let isCtrlActive: Bool
    let onToggleCtrl: () -> Void
    let onSendKey: (TerminalQuickKey) -> Void

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                Button(action: onToggleCtrl) {
                    Text("Ctrl")
                        .font(GoatTokens.Typography.mono)
                        .foregroundStyle(isCtrlActive ? palette.primaryForeground.color : palette.foreground.color)
                        .padding(.horizontal, 11)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(isCtrlActive ? palette.primary.color : palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 10, style: .continuous)
                                .strokeBorder(
                                    isCtrlActive ? Color.clear : palette.border.color,
                                    lineWidth: GoatTokens.Layout.borderWidth
                                )
                        )
                }
                .buttonStyle(.plain)
                .disabled(isDisabled)
                .opacity(isDisabled ? 0.45 : 1.0)
                .accessibilityLabel("Control modifier")
                .accessibilityAddTraits(isCtrlActive ? .isSelected : [])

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
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                            )
                    }
                    .buttonStyle(.plain)
                    .disabled(isDisabled)
                    .opacity(isDisabled ? 0.45 : 1.0)
                    .accessibilityLabel(key.accessibilityLabel)
                }
            }
        }
    }
}
