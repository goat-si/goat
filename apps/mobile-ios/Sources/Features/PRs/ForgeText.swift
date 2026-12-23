import Foundation

/// Text of the Git, pull request and issue screens, translated in Resources/Localizable.xcstrings.
enum ForgeText: String, CaseIterable {
    case publishToGitHub = "git_publish_to_github"
    case publishRowHint = "git_publish_row_hint"
    case repository = "git_publish_repository"
    case privateRepository = "git_publish_private"
    case privateHint = "git_publish_private_hint"
    case publicHint = "git_publish_public_hint"
    case publishingAs = "git_publish_account"
    case publishNeedsSignIn = "git_publish_needs_sign_in"
    case publish = "git_publish_action"
    case publishing = "git_publish_running"
    case published = "git_publish_done"
    case publishedWithoutPush = "git_publish_done_without_push"
    case fieldTitle = "git_create_pr_title"
    case fieldDescription = "git_create_pr_description"
    case fieldBase = "git_create_pr_base"
    case defaultBranch = "git_create_pr_default_branch"
    case createAsDraft = "git_create_pr_draft"
    case optional = "git_create_pr_optional"
    case emptyFieldsHint = "git_create_pr_empty_hint"
    case searchBranches = "git_branches_search"
    case remoteBranches = "git_branches_remote_section"
    case remoteBranchHint = "git_branches_remote_hint"
    case noMatchingBranches = "git_branches_no_match"
    case tooManyLabels = "issue_edit_too_many_labels"

    var english: String {
        switch self {
        case .publishToGitHub: "Publish to GitHub"
        case .publishRowHint: "This repository has no remote yet."
        case .repository: "Repository"
        case .privateRepository: "Private repository"
        case .privateHint: "Only people you invite can see it."
        case .publicHint: "Anyone on the internet can see it."
        case .publishingAs: "Publishing as %@"
        case .publishNeedsSignIn: "Sign in to GitHub on this computer first, then try again."
        case .publish: "Publish"
        case .publishing: "Publishing…"
        case .published: "Published %@"
        case .publishedWithoutPush: "Created %@, but the branch was not pushed."
        case .fieldTitle: "Title"
        case .fieldDescription: "Description"
        case .fieldBase: "Base branch"
        case .defaultBranch: "Default branch"
        case .createAsDraft: "Create as draft"
        case .optional: "Optional"
        case .emptyFieldsHint: "GOAT fills in anything you leave empty."
        case .searchBranches: "Search branches"
        case .remoteBranches: "Remote branches"
        case .remoteBranchHint: "Creates a local branch that tracks it"
        case .noMatchingBranches: "No matching branches"
        case .tooManyLabels: "This issue has more than 30 labels or assignees, so edit them on the web."
        }
    }

    func string(_ locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(forKey: rawValue, defaultValue: english, locale: locale)
    }

    func format(_ locale: Locale = GoatL10n.activeLocale, _ arguments: any CVarArg...) -> String {
        String(format: string(locale), locale: locale, arguments: arguments)
    }
}
