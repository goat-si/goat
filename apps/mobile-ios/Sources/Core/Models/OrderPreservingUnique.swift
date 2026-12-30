extension Sequence {
    /// Drops repeats. The first of the matching elements keeps its place.
    func uniqued(by matches: (Element, Element) -> Bool) -> [Element] {
        reduce(into: []) { kept, next in
            if !kept.contains(where: { matches($0, next) }) { kept.append(next) }
        }
    }
}

extension Sequence where Element: Hashable {
    /// Drops repeats. The first of the equal elements keeps its place.
    func uniqued() -> [Element] {
        var seen = Set<Element>()
        return filter { seen.insert($0).inserted }
    }
}
