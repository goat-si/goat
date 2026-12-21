import Foundation

extension GoatBotFullViewModel {
    // MARK: - Bot Chat Proposals (`B18-BOT-02`)

    /// Proposals from `list_bot_proposals` that are NOT already rendered inline in `rows`.
    public var standaloneProposals: [GoatBotProposal] {
        var inlineIDs: Set<String> = []
        for row in rows {
            if case .proposal(let p) = row.kind {
                inlineIDs.insert(p.proposalID)
            }
        }
        return proposals.filter { !inlineIDs.contains($0.proposalID) }
    }

    public func effectiveProposalStatus(_ proposal: GoatBotProposal) -> GoatBotProposalStatus {
        if let settled = settledProposalStatusByID[proposal.proposalID] {
            return settled
        }
        if proposal.isExpired(at: now()) && proposal.status == .pending {
            return .expired
        }
        return proposal.status
    }

    public func isProposalExpired(_ proposal: GoatBotProposal) -> Bool {
        proposal.isExpired(at: now())
    }

    public func isProposalDeferred(_ proposalID: String) -> Bool {
        deferredProposalIDs.contains(proposalID)
    }

    public func canResolveProposal(_ proposal: GoatBotProposal) -> Bool {
        guard bot?.isConnected == true, canResolveProposals else { return false }
        guard effectiveProposalStatus(proposal) == .pending else { return false }
        guard !isProposalExpired(proposal) else { return false }
        return !proposalsInFlight.contains(proposal.proposalID)
    }

    public func deferProposal(_ proposal: GoatBotProposal) {
        guard effectiveProposalStatus(proposal) == .pending, !isProposalExpired(proposal) else { return }
        deferredProposalIDs.insert(proposal.proposalID)
    }

    public func restoreDeferredProposal(_ proposalID: String) {
        deferredProposalIDs.remove(proposalID)
    }

    /// Resolves a bot proposal (`accept: true` creates the member bot; `accept: false` dismisses it).
    /// Enforces single-flight locking (RN `GoatBotNativeFeed.test.tsx`: rapid double-taps send only one RPC)
    /// and re-opens the card with an alert on failure (`"Couldn't resolve proposal"`).
    public func resolveProposal(_ proposal: GoatBotProposal, accept: Bool) async {
        guard let bot, canResolveProposal(proposal) else { return }
        let id = proposal.proposalID
        proposalsInFlight.insert(id)
        proposalErrors[id] = nil
        let captured = generation
        let serviceBotID = canonicalServiceBotID(for: bot)
        do {
            let result = try await service.resolveProposal(botID: serviceBotID, proposalID: id, accept: accept)
            guard captured == generation else { return }
            proposalsInFlight.remove(id)
            deferredProposalIDs.remove(id)
            settledProposalStatusByID[id] = result.status
            if accept, let refreshWorkspace = onRetryWorkspaceRefresh {
                Task { await refreshWorkspace() }
            }
        } catch is CancellationError {
            guard captured == generation else { return }
            proposalsInFlight.remove(id)
        } catch {
            guard captured == generation else { return }
            proposalsInFlight.remove(id)
            let msg = Self.message(for: error)
            proposalErrors[id] = msg
            alert = GoatBotAlertMessage(
                title: GoatBotProposalCopy.resolveFailedTitle(),
                message: msg
            )
        }
    }

    func applyProposals(_ incoming: [GoatBotProposal]) {
        if proposals != incoming {
            proposals = incoming
        }
        var knownIDs = Set(incoming.map(\.proposalID))
        for row in rows {
            if case .proposal(let p) = row.kind {
                knownIDs.insert(p.proposalID)
            }
        }
        let nextInFlight = proposalsInFlight.filter { knownIDs.contains($0) }
        if proposalsInFlight != nextInFlight { proposalsInFlight = nextInFlight }
        let nextErrors = proposalErrors.filter { knownIDs.contains($0.key) }
        if proposalErrors != nextErrors { proposalErrors = nextErrors }
        for item in incoming where item.status != .pending {
            settledProposalStatusByID[item.proposalID] = item.status
        }
    }

    // MARK: - Bot Home Files (`listBotArtifacts` / hydrated artifact sizes & previews)

    public var filteredBotFiles: [GoatBotArtifactFile] {
        GoatBotFilesFormatting.filter(botFiles, by: botFilesFilter, query: botFilesSearchQuery)
    }

    public func loadBotFiles(force: Bool = false) async {
        guard let bot else { return }
        if !force, botFilesPhase == .loaded { return }
        guard bot.isConnected else {
            // P1-3: stay `.idle` while offline so reconnecting immediately loads real files instead of showing stale empty `.loaded`.
            botFilesPhase = .idle
            return
        }
        let captured = homeGeneration
        let serviceBotID = canonicalServiceBotID(for: bot)
        botFilesPhase = .loading
        botFilesError = nil
        do {
            let listing = try await service.listBotFiles(botID: serviceBotID)
            guard captured == homeGeneration, !Task.isCancelled else { return }
            botFiles = listing.files
            botFilesTruncated = listing.truncated
            botFilesSupported = listing.supported
            botFilesPhase = .loaded
        } catch is CancellationError {
            return
        } catch {
            guard captured == homeGeneration, !Task.isCancelled else { return }
            botFilesError = Self.message(for: error)
            botFilesPhase = .failed
        }
    }

    public func openBotFilePreview(_ file: GoatBotArtifactFile) async {
        guard let bot else { return }
        let captured = homeGeneration
        let serviceBotID = canonicalServiceBotID(for: bot)
        presentedBotFilePreview = GoatBotPresentedFilePreview(file: file, isLoading: true)
        do {
            let preview = try await service.readBotFilePreview(botID: serviceBotID, file: file)
            guard captured == homeGeneration, !Task.isCancelled else { return }
            guard presentedBotFilePreview?.file.id == file.id else { return }
            presentedBotFilePreview = GoatBotPresentedFilePreview(file: file, isLoading: false, preview: preview)
        } catch is CancellationError {
            return
        } catch {
            guard captured == homeGeneration, !Task.isCancelled else { return }
            guard presentedBotFilePreview?.file.id == file.id else { return }
            presentedBotFilePreview = GoatBotPresentedFilePreview(
                file: file,
                isLoading: false,
                preview: nil,
                errorMessage: Self.message(for: error)
            )
        }
    }

    public func dismissBotFilePreview() {
        presentedBotFilePreview = nil
    }

    public func openBotFileInArtifactViewer(_ file: GoatBotArtifactFile) {
        guard let artifactID = file.artifactID, !artifactID.isEmpty else { return }
        let ref = GoatBotArtifactRef(
            artifactID: artifactID,
            title: file.fileName,
            version: file.latestVersion,
            machineLabel: machineLabel,
            machineID: bot?.machineID ?? requestedMachineID
        )
        presentedBotFilePreview = nil
        openArtifact(ref)
    }
}
