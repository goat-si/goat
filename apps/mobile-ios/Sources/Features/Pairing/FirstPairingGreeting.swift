import Foundation
import Observation

/// While GOAT's face goes through the first pairing and its happy hop, questions of the app itself wait. A system alert would
/// pause the app in the middle of it.
@MainActor
@Observable
final class FirstPairingGreeting {
    static let shared = FirstPairingGreeting()
    private var faces: Set<UUID> = []

    var isRunning: Bool { !faces.isEmpty }

    func set(_ isRunning: Bool, for face: UUID) {
        guard isRunning != faces.contains(face) else { return }
        if isRunning { faces.insert(face) } else { faces.remove(face) }
    }
}
