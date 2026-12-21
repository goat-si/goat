import SwiftUI

// MARK: - Vector Palette Theme (Recessed Precision Light & Dark)

struct MermaidVectorTheme: Sendable {
    let canvasBackground: Color
    let nodeFill: Color
    let decisionFill: Color
    let nodeBorder: Color
    let decisionBorder: Color
    let nodeText: Color
    let edgeStroke: Color
    let edgeLabelBackground: Color
    let edgeLabelBorder: Color
    let edgeLabelText: Color

    static func make(palette: GoatColorPalette, colorScheme: ColorScheme) -> MermaidVectorTheme {
        let isDark = (colorScheme == .dark)
        return MermaidVectorTheme(
            canvasBackground: palette.card.color,
            nodeFill: isDark
                ? Color(.sRGB, red: 0.180, green: 0.192, blue: 0.224, opacity: 1)
                : Color(.sRGB, red: 0.955, green: 0.961, blue: 0.973, opacity: 1),
            decisionFill: isDark
                ? Color(.sRGB, red: 0.212, green: 0.228, blue: 0.268, opacity: 1)
                : Color(.sRGB, red: 0.922, green: 0.935, blue: 0.960, opacity: 1),
            nodeBorder: palette.foreground.color.opacity(isDark ? 0.28 : 0.22),
            decisionBorder: palette.focus.color.opacity(isDark ? 0.54 : 0.44),
            nodeText: palette.foreground.color,
            edgeStroke: palette.foreground.color.opacity(isDark ? 0.58 : 0.48),
            edgeLabelBackground: palette.card.color,
            edgeLabelBorder: palette.foreground.color.opacity(isDark ? 0.24 : 0.18),
            edgeLabelText: palette.foregroundMuted.color
        )
    }
}

// MARK: - 2D Graph Vector Canvas

/// Native SwiftUI `Canvas` renderer for laid-out Mermaid flowcharts, state, class, and ER graphs.
/// Draws true geometric node shapes (rounded rect, diamond, stadium, circle, cylinder, hexagon),
/// routed cubic Bezier edges with tangent-aligned arrowheads, centered Korean-friendly labels,
/// and opaque pill badges for edge labels.
struct MermaidGraphCanvasView: View {
    let layout: MermaidGraphLayout
    let palette: GoatColorPalette
    let colorScheme: ColorScheme
    let fitToContainer: Bool

    init(
        layout: MermaidGraphLayout,
        palette: GoatColorPalette,
        colorScheme: ColorScheme,
        fitToContainer: Bool = false
    ) {
        self.layout = layout
        self.palette = palette
        self.colorScheme = colorScheme
        self.fitToContainer = fitToContainer
    }

    var body: some View {
        let theme = MermaidVectorTheme.make(palette: palette, colorScheme: colorScheme)
        let canvas = Canvas { context, size in
            let safeW = max(layout.width, 1)
            let safeH = max(layout.height, 1)
            let scale = min(size.width / safeW, size.height / safeH)
            let offsetX = (size.width - safeW * scale) / 2
            let offsetY = (size.height - safeH * scale) / 2

            var ctx = context
            ctx.translateBy(x: offsetX, y: offsetY)
            ctx.scaleBy(x: scale, y: scale)

            drawEdges(in: &ctx, theme: theme)
            drawNodes(in: &ctx, theme: theme)
            drawEdgeLabels(in: &ctx, theme: theme)
        }

        if fitToContainer {
            canvas
                .aspectRatio(max(layout.width, 1) / max(layout.height, 1), contentMode: .fit)
        } else {
            canvas
                .frame(width: layout.width, height: layout.height)
        }
    }

    private func drawEdges(in context: inout GraphicsContext, theme: MermaidVectorTheme) {
        for item in layout.edges {
            let lineWidth: CGFloat = item.edge.isThick ? 2.4 : 1.5
            let strokeStyle: StrokeStyle
            if item.edge.isDashed {
                strokeStyle = StrokeStyle(lineWidth: lineWidth, lineCap: .round, lineJoin: .round, dash: [6, 4])
            } else {
                strokeStyle = StrokeStyle(lineWidth: lineWidth, lineCap: .round, lineJoin: .round)
            }

            let arrivalVector = arrivalDirection(for: item)
            let strokeEnd: CGPoint
            if item.edge.hasArrowhead {
                let trim: CGFloat = 5.5
                strokeEnd = CGPoint(
                    x: item.end.x - arrivalVector.dx * trim,
                    y: item.end.y - arrivalVector.dy * trim
                )
            } else {
                strokeEnd = item.end
            }

            var path = Path()
            path.move(to: item.start)
            path.addCurve(to: strokeEnd, control1: item.control1, control2: item.control2)
            context.stroke(path, with: .color(theme.edgeStroke), style: strokeStyle)

            if item.edge.hasArrowhead {
                drawArrowhead(in: &context, tip: item.end, direction: arrivalVector, color: theme.edgeStroke)
            }
        }
    }

    private func drawNodes(in context: inout GraphicsContext, theme: MermaidVectorTheme) {
        for placed in layout.nodes {
            let rect = placed.rect
            let shape = placed.node.shape
            let isDecision = (shape == .diamond || shape == .hexagon || shape == .circle)
            let fillColor = isDecision ? theme.decisionFill : theme.nodeFill
            let borderColor = (shape == .diamond) ? theme.decisionBorder : theme.nodeBorder
            let borderWidth: CGFloat = (shape == .diamond) ? 1.35 : 1.25

            switch shape {
            case .rectangle:
                let path = Path(roundedRect: rect, cornerRadius: 8, style: .continuous)
                context.fill(path, with: .color(fillColor))
                context.stroke(path, with: .color(borderColor), lineWidth: borderWidth)

            case .rounded:
                let path = Path(roundedRect: rect, cornerRadius: 14, style: .continuous)
                context.fill(path, with: .color(fillColor))
                context.stroke(path, with: .color(borderColor), lineWidth: borderWidth)

            case .stadium:
                let path = Path(roundedRect: rect, cornerRadius: rect.height / 2, style: .continuous)
                context.fill(path, with: .color(fillColor))
                context.stroke(path, with: .color(borderColor), lineWidth: borderWidth)

            case .circle:
                let path = Path(ellipseIn: rect)
                context.fill(path, with: .color(fillColor))
                context.stroke(path, with: .color(borderColor), lineWidth: borderWidth)

            case .diamond:
                let path = diamondPath(in: rect)
                context.fill(path, with: .color(fillColor))
                context.stroke(
                    path,
                    with: .color(borderColor),
                    style: StrokeStyle(lineWidth: borderWidth, lineCap: .round, lineJoin: .round)
                )

            case .hexagon:
                let path = hexagonPath(in: rect)
                context.fill(path, with: .color(fillColor))
                context.stroke(
                    path,
                    with: .color(borderColor),
                    style: StrokeStyle(lineWidth: borderWidth, lineCap: .round, lineJoin: .round)
                )

            case .cylinder:
                drawCylinder(
                    in: &context,
                    rect: rect,
                    fill: fillColor,
                    border: borderColor,
                    lineWidth: borderWidth
                )
            }

            drawCenteredLines(
                placed.wrappedLines,
                in: &context,
                center: CGPoint(x: rect.midX, y: rect.midY + (shape == .cylinder ? 3 : 0)),
                font: .system(size: MermaidGraphLayoutEngine.nodeFontSize, weight: .medium),
                lineHeight: MermaidGraphLayoutEngine.nodeLineHeight,
                color: theme.nodeText
            )
        }
    }

    private func drawEdgeLabels(in context: inout GraphicsContext, theme: MermaidVectorTheme) {
        for item in layout.edges {
            guard let label = item.edge.label,
                  !label.isEmpty,
                  let center = item.labelCenter,
                  let size = item.labelSize
            else { continue }

            let pillRect = CGRect(
                x: center.x - size.width / 2,
                y: center.y - size.height / 2,
                width: size.width,
                height: size.height
            )
            let pillPath = Path(roundedRect: pillRect, cornerRadius: 6, style: .continuous)
            context.fill(pillPath, with: .color(theme.edgeLabelBackground))
            context.stroke(pillPath, with: .color(theme.edgeLabelBorder), lineWidth: 0.85)

            let resolved = context.resolve(
                Text(verbatim: label)
                    .font(.system(size: MermaidGraphLayoutEngine.edgeLabelFontSize, weight: .medium))
                    .foregroundStyle(theme.edgeLabelText)
            )
            context.draw(resolved, at: center, anchor: .center)
        }
    }

    // MARK: - Vector Shape Helpers

    private func diamondPath(in rect: CGRect) -> Path {
        var path = Path()
        path.move(to: CGPoint(x: rect.midX, y: rect.minY))
        path.addLine(to: CGPoint(x: rect.maxX, y: rect.midY))
        path.addLine(to: CGPoint(x: rect.midX, y: rect.maxY))
        path.addLine(to: CGPoint(x: rect.minX, y: rect.midY))
        path.closeSubpath()
        return path
    }

    private func hexagonPath(in rect: CGRect) -> Path {
        let inset = min(14, rect.width * 0.16)
        var path = Path()
        path.move(to: CGPoint(x: rect.minX + inset, y: rect.minY))
        path.addLine(to: CGPoint(x: rect.maxX - inset, y: rect.minY))
        path.addLine(to: CGPoint(x: rect.maxX, y: rect.midY))
        path.addLine(to: CGPoint(x: rect.maxX - inset, y: rect.maxY))
        path.addLine(to: CGPoint(x: rect.minX + inset, y: rect.maxY))
        path.addLine(to: CGPoint(x: rect.minX, y: rect.midY))
        path.closeSubpath()
        return path
    }

    private func drawCylinder(
        in context: inout GraphicsContext,
        rect: CGRect,
        fill: Color,
        border: Color,
        lineWidth: CGFloat
    ) {
        let capH = min(12, rect.height * 0.24)
        let topOval = CGRect(x: rect.minX, y: rect.minY, width: rect.width, height: capH)
        let bottomOval = CGRect(x: rect.minX, y: rect.maxY - capH, width: rect.width, height: capH)

        var body = Path()
        body.move(to: CGPoint(x: rect.minX, y: topOval.midY))
        body.addLine(to: CGPoint(x: rect.minX, y: bottomOval.midY))
        body.addCurve(
            to: CGPoint(x: rect.maxX, y: bottomOval.midY),
            control1: CGPoint(x: rect.minX, y: rect.maxY + capH * 0.15),
            control2: CGPoint(x: rect.maxX, y: rect.maxY + capH * 0.15)
        )
        body.addLine(to: CGPoint(x: rect.maxX, y: topOval.midY))
        body.closeSubpath()

        context.fill(body, with: .color(fill))
        context.fill(Path(ellipseIn: topOval), with: .color(fill))

        var outline = Path()
        outline.move(to: CGPoint(x: rect.minX, y: topOval.midY))
        outline.addLine(to: CGPoint(x: rect.minX, y: bottomOval.midY))
        outline.addCurve(
            to: CGPoint(x: rect.maxX, y: bottomOval.midY),
            control1: CGPoint(x: rect.minX, y: rect.maxY + capH * 0.15),
            control2: CGPoint(x: rect.maxX, y: rect.maxY + capH * 0.15)
        )
        outline.addLine(to: CGPoint(x: rect.maxX, y: topOval.midY))
        context.stroke(outline, with: .color(border), style: StrokeStyle(lineWidth: lineWidth, lineCap: .round))
        context.stroke(Path(ellipseIn: topOval), with: .color(border), lineWidth: lineWidth)
    }

    private func arrivalDirection(for item: MermaidPositionedEdge) -> CGVector {
        let candidates = [
            CGVector(dx: item.end.x - item.control2.x, dy: item.end.y - item.control2.y),
            CGVector(dx: item.end.x - item.control1.x, dy: item.end.y - item.control1.y),
            CGVector(dx: item.end.x - item.start.x, dy: item.end.y - item.start.y),
        ]
        for v in candidates {
            let len = hypot(v.dx, v.dy)
            if len > 0.001 {
                return CGVector(dx: v.dx / len, dy: v.dy / len)
            }
        }
        return CGVector(dx: 1, dy: 0)
    }

    private func drawArrowhead(
        in context: inout GraphicsContext,
        tip: CGPoint,
        direction: CGVector,
        color: Color
    ) {
        let angle = atan2(direction.dy, direction.dx)
        let headLen: CGFloat = 9
        let spread: CGFloat = 26 * .pi / 180
        let left = CGPoint(
            x: tip.x - headLen * cos(angle - spread),
            y: tip.y - headLen * sin(angle - spread)
        )
        let right = CGPoint(
            x: tip.x - headLen * cos(angle + spread),
            y: tip.y - headLen * sin(angle + spread)
        )
        var arrow = Path()
        arrow.move(to: tip)
        arrow.addLine(to: left)
        arrow.addLine(to: right)
        arrow.closeSubpath()
        context.fill(arrow, with: .color(color))
    }

    private func drawCenteredLines(
        _ lines: [String],
        in context: inout GraphicsContext,
        center: CGPoint,
        font: Font,
        lineHeight: CGFloat,
        color: Color
    ) {
        guard !lines.isEmpty else { return }
        let totalHeight = CGFloat(lines.count) * lineHeight
        let startY = center.y - totalHeight / 2 + lineHeight / 2
        for (idx, line) in lines.enumerated() {
            let resolved = context.resolve(
                Text(verbatim: line)
                    .font(font)
                    .foregroundStyle(color)
            )
            context.draw(resolved, at: CGPoint(x: center.x, y: startY + CGFloat(idx) * lineHeight), anchor: .center)
        }
    }
}

// MARK: - Sequence Diagram Vector Canvas

struct MermaidSequenceCanvasView: View {
    let layout: MermaidSequenceLayout
    let palette: GoatColorPalette
    let colorScheme: ColorScheme
    let fitToContainer: Bool

    init(
        layout: MermaidSequenceLayout,
        palette: GoatColorPalette,
        colorScheme: ColorScheme,
        fitToContainer: Bool = false
    ) {
        self.layout = layout
        self.palette = palette
        self.colorScheme = colorScheme
        self.fitToContainer = fitToContainer
    }

    var body: some View {
        let theme = MermaidVectorTheme.make(palette: palette, colorScheme: colorScheme)
        let canvas = Canvas { context, size in
            let safeW = max(layout.width, 1)
            let safeH = max(layout.height, 1)
            let scale = min(size.width / safeW, size.height / safeH)
            let offsetX = (size.width - safeW * scale) / 2
            let offsetY = (size.height - safeH * scale) / 2

            var ctx = context
            ctx.translateBy(x: offsetX, y: offsetY)
            ctx.scaleBy(x: scale, y: scale)

            drawParticipants(in: &ctx, theme: theme)
            drawMessages(in: &ctx, theme: theme)
        }

        if fitToContainer {
            canvas
                .aspectRatio(max(layout.width, 1) / max(layout.height, 1), contentMode: .fit)
        } else {
            canvas
                .frame(width: layout.width, height: layout.height)
        }
    }

    private func drawParticipants(in context: inout GraphicsContext, theme: MermaidVectorTheme) {
        let lifelineStyle = StrokeStyle(lineWidth: 1.2, lineCap: .round, dash: [5, 4])
        for participant in layout.participants {
            var line = Path()
            line.move(to: CGPoint(x: participant.lifelineX, y: participant.topRect.maxY))
            line.addLine(to: CGPoint(x: participant.lifelineX, y: participant.bottomRect.minY))
            context.stroke(line, with: .color(theme.nodeBorder), style: lifelineStyle)

            for rect in [participant.topRect, participant.bottomRect] {
                let box = Path(roundedRect: rect, cornerRadius: 8, style: .continuous)
                context.fill(box, with: .color(theme.nodeFill))
                context.stroke(box, with: .color(theme.nodeBorder), lineWidth: 1.25)
                let text = context.resolve(
                    Text(verbatim: participant.name)
                        .font(.system(size: 12.5, weight: .semibold))
                        .foregroundStyle(theme.nodeText)
                )
                context.draw(text, at: CGPoint(x: rect.midX, y: rect.midY), anchor: .center)
            }
        }
    }

    private func drawMessages(in context: inout GraphicsContext, theme: MermaidVectorTheme) {
        for item in layout.messages {
            let style = item.message.isDashed
                ? StrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .round, dash: [6, 4])
                : StrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .round)

            if item.isSelf {
                let loopW: CGFloat = 32
                let loopH: CGFloat = 18
                var loop = Path()
                loop.move(to: CGPoint(x: item.fromX, y: item.y))
                loop.addLine(to: CGPoint(x: item.fromX + loopW, y: item.y))
                loop.addLine(to: CGPoint(x: item.fromX + loopW, y: item.y + loopH))
                loop.addLine(to: CGPoint(x: item.fromX + 5, y: item.y + loopH))
                context.stroke(loop, with: .color(theme.edgeStroke), style: style)
                drawSequenceArrowhead(
                    in: &context,
                    tip: CGPoint(x: item.fromX, y: item.y + loopH),
                    pointingRight: false,
                    color: theme.edgeStroke
                )
                let label = context.resolve(
                    Text(verbatim: item.message.label)
                        .font(.system(size: 12, weight: .regular))
                        .foregroundStyle(theme.nodeText)
                )
                context.draw(label, at: CGPoint(x: item.fromX + loopW + 8, y: item.y + loopH / 2), anchor: .leading)
            } else {
                let pointingRight = item.toX >= item.fromX
                let trim: CGFloat = pointingRight ? -5.5 : 5.5
                var line = Path()
                line.move(to: CGPoint(x: item.fromX, y: item.y))
                line.addLine(to: CGPoint(x: item.toX + trim, y: item.y))
                context.stroke(line, with: .color(theme.edgeStroke), style: style)
                drawSequenceArrowhead(
                    in: &context,
                    tip: CGPoint(x: item.toX, y: item.y),
                    pointingRight: pointingRight,
                    color: theme.edgeStroke
                )
                let label = context.resolve(
                    Text(verbatim: item.message.label)
                        .font(.system(size: 12, weight: .regular))
                        .foregroundStyle(theme.nodeText)
                )
                context.draw(
                    label,
                    at: CGPoint(x: (item.fromX + item.toX) / 2, y: item.y - 10),
                    anchor: .center
                )
            }
        }
    }

    private func drawSequenceArrowhead(
        in context: inout GraphicsContext,
        tip: CGPoint,
        pointingRight: Bool,
        color: Color
    ) {
        let sign: CGFloat = pointingRight ? -1 : 1
        var arrow = Path()
        arrow.move(to: tip)
        arrow.addLine(to: CGPoint(x: tip.x + sign * 8.5, y: tip.y - 4.2))
        arrow.addLine(to: CGPoint(x: tip.x + sign * 8.5, y: tip.y + 4.2))
        arrow.closeSubpath()
        context.fill(arrow, with: .color(color))
    }
}
