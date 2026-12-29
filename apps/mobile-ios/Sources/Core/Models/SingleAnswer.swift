import Foundation

/// Passes on the first answer and drops the others. A continuation that is resumed twice ends the app, and some system callbacks come
/// twice.
@MainActor
final class SingleAnswer<Value> {
    private var pass: (@MainActor (Value) -> Void)?

    init(_ pass: @escaping @MainActor (Value) -> Void) {
        self.pass = pass
    }

    func callAsFunction(_ value: Value) {
        let first = pass
        pass = nil
        first?(value)
    }
}
