import Foundation

extension FixedWidthInteger {
    /// The whole part of `value`, or the nearest number this type can hold. NaN is 0. The plain conversion ends the app on NaN, on
    /// infinity and on a number that is too large, which sizes from a layout and numbers from a computer can be.
    init(saturating value: some BinaryFloatingPoint) {
        if let whole = Self(exactly: value.rounded(.towardZero)) {
            self = whole
        } else {
            self = value.isNaN ? 0 : value < 0 ? .min : .max
        }
    }
}
