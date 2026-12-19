package si.goat.mobile.features.domainkit

import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.git.GitBranchesDestination
import si.goat.mobile.features.git.GitCommitDestination
import si.goat.mobile.features.git.GitConfirmDestination
import si.goat.mobile.features.git.GitOverviewDestination
import si.goat.mobile.features.media.MediaStudioDestination
import si.goat.mobile.features.notes.NoteConflictDestination
import si.goat.mobile.features.notes.NoteDestination
import si.goat.mobile.features.notes.NoteStartWorkDestination
import si.goat.mobile.features.notes.NotesDestination
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName

/** Lane A8's routes: RN Git sheets, Notes screens and Media studio. */
fun GoatDestinationRegistry.registerGitNotesMediaDestinations(coreClient: GoatCoreClient) {
    // RN GitOverview, GitCommit, GitBranches, GitConfirm (Stack.tsx:1012-1061).
    register(GoatRouteName.GitOverview) { route -> GitOverviewDestination(route as GoatRoute.GitOverview, coreClient) }
    register(GoatRouteName.GitCommit) { route -> GitCommitDestination(route as GoatRoute.GitCommit, coreClient) }
    register(GoatRouteName.GitBranches) { route -> GitBranchesDestination(route as GoatRoute.GitBranches, coreClient) }
    register(GoatRouteName.GitConfirm) { route -> GitConfirmDestination(route as GoatRoute.GitConfirm, coreClient) }
    // RN Notes, Note, NoteConflict, NoteStartWork (Stack.tsx:684-706).
    register(GoatRouteName.Notes) { NotesDestination(coreClient) }
    register(GoatRouteName.Note) { route -> NoteDestination(route as GoatRoute.Note, coreClient) }
    register(GoatRouteName.NoteConflict) { route -> NoteConflictDestination(route as GoatRoute.NoteConflict, coreClient) }
    register(GoatRouteName.NoteStartWork) { route -> NoteStartWorkDestination(route as GoatRoute.NoteStartWork, coreClient) }
    // RN MediaStudio (Stack.tsx:675-683), opened from the account menu and the composer + menu.
    register(GoatRouteName.MediaStudio) { route -> MediaStudioDestination(route as GoatRoute.MediaStudio, coreClient) }
}
