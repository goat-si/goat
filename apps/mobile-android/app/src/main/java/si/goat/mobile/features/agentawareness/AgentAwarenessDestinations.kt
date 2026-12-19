package si.goat.mobile.features.agentawareness

import androidx.compose.runtime.remember
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Registers Wave 12G agent-awareness destinations on [GoatDestinationRegistry].
 *
 * Presentations (`rnFormSheet(0.5f, 0.9f)`) live in `navigation/GoatRouteTable.kt:57-59`.
 * RN truth:
 * - `ThreadAgents` -> [ThreadAgentsSheet] (apps/mobile/src/Stack.tsx:1003, ThreadAgentsSheet.tsx:62-206)
 * - `ThreadBackgroundWork` -> [ThreadBackgroundWorkSheet]
 *   (apps/mobile/src/Stack.tsx:994, ThreadBackgroundWorkSheet.tsx:47-137)
 */
internal fun GoatDestinationRegistry.registerAgentAwarenessDestinations(
    coreClient: GoatCoreClient,
) {
    register(GoatRouteName.ThreadAgents) { route ->
        val ref = (route as GoatRoute.ThreadAgents).ref
        val navigator = LocalGoatNavigator.current
        val repository = remember(coreClient, ref.threadId) {
            CoreAgentAwarenessRepository(coreClient, parentThreadId = ref.threadId)
        }
        ThreadAgentsSheet(
            environmentId = ref.environmentId,
            threadId = ref.threadId,
            repository = repository,
            onBack = { navigator.goBack() },
            canOpenThread = { target ->
                val childRoute = GoatRoute.Thread(
                    GoatThreadTarget.Existing(GoatThreadRef(target.environmentId, target.threadId)),
                )
                navigator.canDraw(childRoute)
            },
            onOpenThread = { target ->
                val childRoute = GoatRoute.Thread(
                    GoatThreadTarget.Existing(GoatThreadRef(target.environmentId, target.threadId)),
                )
                if (navigator.canDraw(childRoute)) {
                    navigator.replace(childRoute)
                }
            },
        )
    }

    register(GoatRouteName.ThreadBackgroundWork) { route ->
        val ref = (route as GoatRoute.ThreadBackgroundWork).ref
        val navigator = LocalGoatNavigator.current
        val repository = remember(coreClient, ref.threadId) {
            CoreAgentAwarenessRepository(coreClient, parentThreadId = ref.threadId)
        }
        ThreadBackgroundWorkSheet(
            threadId = ref.threadId,
            repository = repository,
            onBack = { navigator.goBack() },
            canOpenChildThread = { childThreadId ->
                val childRoute = GoatRoute.Thread(
                    GoatThreadTarget.Existing(GoatThreadRef(ref.environmentId, childThreadId)),
                )
                navigator.canDraw(childRoute)
            },
            onOpenChildThread = { childThreadId ->
                val childRoute = GoatRoute.Thread(
                    GoatThreadTarget.Existing(GoatThreadRef(ref.environmentId, childThreadId)),
                )
                if (navigator.canDraw(childRoute)) {
                    navigator.replace(childRoute)
                }
            },
        )
    }
}
