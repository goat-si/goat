import SwiftUI

struct AgentFloatingChrome<S: InsettableShape, Content: View>: View {
    var shape: S
    @ViewBuilder var content: () -> Content
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var scheme

    private var useLiquidGlass: Bool {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            return SubagentCapsuleChrome.resolve(isIOS26: true) == .liquidGlass
        }
        #endif
        return SubagentCapsuleChrome.resolve(isIOS26: false) == .liquidGlass
    }

    var body: some View {
        if useLiquidGlass {
            liquidBody
        } else {
            frostedBody
        }
    }

    @ViewBuilder
    private var liquidBody: some View {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            content().glassEffect(.regular.interactive(), in: shape)
        } else {
            frostedBody
        }
        #else
        frostedBody
        #endif
    }

    private var frostedBody: some View {
        content()
            .background(.ultraThinMaterial, in: shape)
            .overlay {
                shape.strokeBorder(
                    LinearGradient(
                        colors: [
                            Color.white.opacity(scheme == .dark ? 0.18 : 0.55),
                            palette.border.color,
                        ],
                        startPoint: .top,
                        endPoint: .bottom
                    ),
                    lineWidth: 0.5
                )
            }
            .shadow(color: Color.black.opacity(scheme == .dark ? 0.40 : 0.12), radius: 16, y: 8)
    }
}
