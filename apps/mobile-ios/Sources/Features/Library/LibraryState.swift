import Foundation

public enum LibrarySettingsLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(LibrarySettingsSnapshot)
    case failed(String)
}

public enum VolatileCacheClearState: Sendable, Equatable {
    case idle
    case clearing
    case cleared(preservedDurableCount: Int)
    case failed(String)
}
