import Foundation

extension Array {
    /// Whether the row at `index` is the first of its group, which has a heading of its own.
    ///
    /// Ask the array the rows were made from, not the model: a lazy list can build a row again after the model has fewer of them. An index
    /// past the end is answered all the same.
    func startsGroup(at index: Int, by group: (Element) -> some Equatable) -> Bool {
        guard indices.contains(index), index > 0 else { return index <= 0 }
        return group(self[index - 1]) != group(self[index])
    }
}
