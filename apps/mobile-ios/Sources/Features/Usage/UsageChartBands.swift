import Foundation

struct UsageBandPoint: Identifiable {
    let key: String
    let bottom: Double
    let top: Double
    var id: String { key }
}

struct UsageProviderBand: Identifiable {
    let provider: UsageProviderKind
    let points: [UsageBandPoint]
    var id: UsageProviderKind { provider }
}

func usageProviderBands(_ columns: [UsageChartColumn]) -> [UsageProviderBand] {
    var bottoms = Array(repeating: 0.0, count: columns.count)
    return UsageProviderKind.displayOrder.compactMap { provider in
        guard columns.contains(where: { $0.segments.contains(where: { $0.provider == provider && $0.value > 0 }) }) else { return nil }
        let points = columns.enumerated().map { index, column in
            let bottom = bottoms[index]
            let value = column.segments.first { $0.provider == provider }?.value ?? 0
            bottoms[index] += max(0, value)
            return UsageBandPoint(key: column.key, bottom: bottom, top: bottoms[index])
        }
        return UsageProviderBand(provider: provider, points: points)
    }
}
