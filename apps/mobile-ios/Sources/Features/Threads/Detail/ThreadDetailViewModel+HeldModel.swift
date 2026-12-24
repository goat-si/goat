import Foundation

/// A model of another provider picked while a turn runs. The computer would stop the turn to switch, so the pick waits for its end
/// (`shouldDeferProviderSwitch`, apps/web/src/providers/lock.ts).
extension ThreadDetailViewModel {
    private var isTurnRunning: Bool { isStreamingActive || runState.canStop }

    /// Keeps a pick that would stop the turn. Everything else goes to the computer at once.
    func holdsModelSwitch(_ next: ComposerConfiguration) -> Bool {
        let state = turnControl
        if isTurnRunning, let current = composerConfig.providerInstanceID, let picked = next.providerInstanceID, current != picked {
            state.heldModel = next
            return true
        }
        guard let held = state.heldModel else { return false }
        // The pick is taken back by choosing a model of the running provider, or the shown one again. A change of effort or mode keeps it.
        if next == composerConfig || next.modelID != composerConfig.modelID || next.providerInstanceID == held.providerInstanceID {
            state.heldModel = nil
        }
        return false
    }

    /// Runs after every change of the turn.
    /// The picker went back to the running account, so nothing waits any more. The effort may differ from the shown one, which
    /// `holdsModelSwitch` alone reads as a change of effort that keeps the pick.
    func pickedModel(_ next: ComposerConfiguration) {
        guard let running = composerConfig.providerInstanceID, next.providerInstanceID == running else { return }
        turnControl.heldModel = nil
    }

    /// Runs after every change of the turn.
    func releaseHeldModel() {
        guard turnControl.heldModel != nil, isDetailLoaded, !isTurnRunning else { return }
        Task { await switchToHeldModel() }
    }

    /// "Stop turn and switch", and the end of the turn.
    func switchToHeldModel() async {
        guard var next = turnControl.heldModel else { return }
        turnControl.heldModel = nil
        // Modes changed since the pick stay as they are now.
        next.runtimeMode = composerConfig.runtimeMode
        next.interactionMode = composerConfig.interactionMode
        await writeComposerConfiguration(next)
    }
}
