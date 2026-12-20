import SwiftUI

struct AgentText: ViewModifier {
    var weight: Font.Weight
    var digits: Bool
    @ScaledMetric private var size: CGFloat

    init(size: CGFloat, weight: Font.Weight, relativeTo style: Font.TextStyle, digits: Bool) {
        self.weight = weight
        self.digits = digits
        self._size = ScaledMetric(wrappedValue: size, relativeTo: style)
    }

    func body(content: Content) -> some View {
        content
            .font(.system(size: size, weight: weight))
            .modifier(AgentDigits(enabled: digits))
    }
}

private struct AgentDigits: ViewModifier {
    var enabled: Bool
    func body(content: Content) -> some View {
        if enabled {
            content.monospacedDigit()
        } else {
            content
        }
    }
}

extension View {
    func agentText(
        size: CGFloat,
        weight: Font.Weight = .regular,
        relativeTo style: Font.TextStyle,
        digits: Bool = false
    ) -> some View {
        modifier(AgentText(size: size, weight: weight, relativeTo: style, digits: digits))
    }
}
