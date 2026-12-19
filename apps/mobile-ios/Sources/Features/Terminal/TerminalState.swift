import Foundation

public enum TerminalLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(TerminalSnapshot)
    case failed(String)
}
