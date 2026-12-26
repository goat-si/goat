import Foundation

public enum AddProjectRepositoryLookupOutcome: Sendable, Equatable {
    case found(AddProjectRepositoryRef)
    case failed(String)
    /// A lookup is already running (RN keeps one pending lookup, AddProjectScreen.tsx:458).
    case ignored
}

extension ProjectsManagerViewModel {
    /// Provider repository lookup. RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:457-510 and
    /// packages/client-runtime/src/operations/projects.ts:114-128 (GitHub `owner/` is refused before any lookup).
    public func lookupRepository(environmentID: String, providerID: String, query: String) async -> AddProjectRepositoryLookupOutcome {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !isLookingUpRepository else { return .ignored }
        if providerID == "github",
           trimmed.range(of: #"^[A-Za-z0-9](?:[A-Za-z0-9_-]{0,38})/+$"#, options: .regularExpression) != nil {
            return .failed(AddProjectRepositoryLookupCopy.incompleteGitHubOwner)
        }
        isLookingUpRepository = true
        defer { isLookingUpRepository = false }
        do {
            let repository = try await client.lookupRepository(
                environmentID: environmentID,
                providerID: providerID,
                query: trimmed
            )
            return .found(repository)
        } catch {
            return .failed(repositoryLookupMessage(error))
        }
    }

    private func repositoryLookupMessage(_ error: any Error) -> String {
        if let localized = error as? any LocalizedError, let text = localized.errorDescription, !text.isEmpty {
            return text
        }
        let text = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        return text.isEmpty ? ProjectCopy.genericError : text
    }
}

public enum AddProjectRepositoryLookupCopy {
    // RN: packages/client-runtime/src/operations/projects.ts:118
    public static var incompleteGitHubOwner: String { GoatL10n.sourceText("Enter the full owner/repository name.") }
}

