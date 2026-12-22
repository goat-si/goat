package si.goat.mobile.navigation

import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.git.GitBranchesDestination
import si.goat.mobile.features.git.GitCommitDestination
import si.goat.mobile.features.git.GitConfirmDestination
import si.goat.mobile.features.git.GitOverviewDestination
import si.goat.mobile.features.media.studio.MediaStudioDestination
import si.goat.mobile.features.notes.NoteConflictDestination
import si.goat.mobile.features.notes.NoteDestination
import si.goat.mobile.features.notes.NoteRouteParamKeys
import si.goat.mobile.features.notes.NoteStartWorkDestination
import si.goat.mobile.features.notes.NotesDestination
import si.goat.mobile.features.notes.NotesServiceGate

/** Lane A8's routes: RN Git sheets, Notes screens and Media studio. */
fun GoatDestinationRegistry.registerGitNotesMediaDestinations(coreClient: GoatCoreClient) {
    // RN GitOverview, GitCommit, GitBranches, GitConfirm (Stack.tsx:1012-1061).
    register(GoatRouteName.GitOverview) { route -> GitOverviewDestination(route as GoatRoute.GitOverview, coreClient) }
    register(GoatRouteName.GitCommit) { route -> GitCommitDestination(route as GoatRoute.GitCommit, coreClient) }
    register(GoatRouteName.GitBranches) { route -> GitBranchesDestination(route as GoatRoute.GitBranches, coreClient) }
    register(GoatRouteName.GitConfirm) { route -> GitConfirmDestination(route as GoatRoute.GitConfirm, coreClient) }
    // RN Notes, Note, NoteConflict, NoteStartWork (Stack.tsx:684-706).
    // GOAT 2 computers have no notes service yet, so each one opens only where a computer announces it.
    register(GoatRouteName.Notes) { NotesServiceGate(coreClient) { computers -> NotesDestination(coreClient, computers) } }
    register(GoatRouteName.Note) { route ->
        NotesServiceGate(coreClient, (route as GoatRoute.Note).environmentId) { NoteDestination(route, coreClient) }
    }
    register(GoatRouteName.NoteConflict) { route ->
        NotesServiceGate(coreClient, (route as GoatRoute.NoteConflict).params[NoteRouteParamKeys.ENVIRONMENT_ID].orEmpty()) {
            NoteConflictDestination(route, coreClient)
        }
    }
    register(GoatRouteName.NoteStartWork) { route ->
        NotesServiceGate(coreClient, (route as GoatRoute.NoteStartWork).params[NoteRouteParamKeys.ENVIRONMENT_ID].orEmpty()) {
            NoteStartWorkDestination(route, coreClient)
        }
    }
    // RN MediaStudio (Stack.tsx:675-683), opened from the account menu and the composer + menu.
    register(GoatRouteName.MediaStudio) { route -> MediaStudioDestination(route as GoatRoute.MediaStudio, coreClient) }
}
