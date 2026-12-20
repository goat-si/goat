import Foundation

/// A client that can reach thread boards. The workspace hands its board service to each thread screen, which shows
/// Board in Thread actions only with one (RN `ThreadComposer.tsx:373`). The live client has no board transport yet,
/// so its threads show no Board.
public protocol GoatThreadBoardProviding {
    func makeThreadBoardService() -> any ThreadBoardServiceProtocol
}

extension PreviewGoatCoreClient: GoatThreadBoardProviding {
    /// Every Preview thread has a board (`loadThreadChrome`), so the demo service makes one for any thread.
    public func makeThreadBoardService() -> any ThreadBoardServiceProtocol {
        PreviewThreadBoardService(allowGeneratedFallback: true)
    }
}
