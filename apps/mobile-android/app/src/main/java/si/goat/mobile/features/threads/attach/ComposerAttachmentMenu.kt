package si.goat.mobile.features.threads.attach

import android.content.Context
import android.net.Uri
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerFileAttachmentCapability
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.ThreadPersistenceState
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.features.threads.detail.CameraCaptureUriStore

/**
 * Composer `+` attachment button anchored to RN's exact Android dropdown menu
 * (`apps/mobile/src/features/threads/ComposerAttachmentButton.tsx` and
 * `apps/mobile/src/state/use-composer-attachment-actions.ts`).
 */
@Composable
fun ComposerAttachmentMenuButton(
    threadId: String,
    environmentId: String,
    coreClient: GoatCoreClient,
    existingAttachmentCount: Int,
    onAttachmentsAdded: (List<ComposerAttachment>) -> Int,
    modifier: Modifier = Modifier,
    disabled: Boolean = false,
    isDraft: Boolean = false,
    hostCalls: ComposerAttachHostCalls = coreClient,
    createCameraOutputUri: (Context) -> Uri? = CameraCaptureUriStore::createPendingCaptureUri,
    /** Opens the secret sheet. The menu has no secret row while this is null. */
    onAddSecret: (() -> Unit)? = null,
    /** Key refreshed whenever composer model/persistence selection changes so `+` menu check stays live. */
    persistenceSyncKey: Any? = null,
) {
    val navigator = LocalGoatNavigator.current
    val scope = rememberCoroutineScope()

    var menuExpanded by remember { mutableStateOf(false) }
    var fileCapability by remember(hostCalls, environmentId) {
        mutableStateOf<ComposerFileAttachmentCapability?>(null)
    }
    var persistenceState by remember(hostCalls, threadId) {
        mutableStateOf<ThreadPersistenceState?>(null)
    }

    LaunchedEffect(hostCalls, environmentId, threadId, persistenceSyncKey) {
        fileCapability = when (val cap = hostCalls.getComposerFileAttachmentCapability(environmentId)) {
            is CoreValueResult.Success -> cap.value
            is CoreValueResult.Failure -> null
        }
        persistenceState = when (val persist = hostCalls.getThreadPersistenceState(threadId)) {
            is CoreValueResult.Success -> persist.value
            is CoreValueResult.Failure -> null
        }
    }

    val supportsFiles = fileCapability?.supported == true
    val maxVideoBytes: Long? = fileCapability
        ?.takeIf { it.supported && it.attachmentUploadsEnabled }
        ?.maxUploadBytes
    val maxFileBytes: Long? = fileCapability
        ?.takeIf { it.supported }
        ?.maxUploadBytes
    val canOpenMediaStudio = environmentId.isNotBlank() && navigator.canOpen(GoatRouteName.MediaStudio)

    val menuItems = remember(supportsFiles, isDraft, canOpenMediaStudio, persistenceState) {
        buildComposerAttachmentMenuItems(
            ComposerAttachmentMenuConfig(
                supportsFiles = supportsFiles,
                isDraft = isDraft,
                canOpenMediaStudio = canOpenMediaStudio,
                persistence = persistenceState,
            ),
        )
    }

    val picker = rememberAttachmentPickerController(
        existingCount = existingAttachmentCount,
        supportsFiles = supportsFiles,
        maxVideoBytes = maxVideoBytes,
        maxFileBytes = maxFileBytes,
        failureMode = AttachmentPickerFailureMode.COMPOSER,
        onAttachmentsAdded = onAttachmentsAdded,
        createCameraOutputUri = createCameraOutputUri,
    )

    fun onSelectAction(actionId: ComposerAttachmentMenuActionId) {
        menuExpanded = false
        when (actionId) {
            ComposerAttachmentMenuActionId.PHOTOS -> picker.pickPhotos()
            ComposerAttachmentMenuActionId.CAMERA -> picker.takePhoto()
            ComposerAttachmentMenuActionId.FILES -> picker.pickFiles()
            ComposerAttachmentMenuActionId.MEDIA_STUDIO -> {
                if (!isDraft && canOpenMediaStudio) {
                    navigator.navigate(GoatRoute.MediaStudio(environmentId))
                }
            }
            ComposerAttachmentMenuActionId.PERSISTENCE -> {
                val current = persistenceState ?: return
                if (!current.supported || current.disabled) return
                val nextEnabled = !current.enabled
                scope.launch {
                    when (val result = hostCalls.setThreadPersistenceEnabled(threadId, nextEnabled)) {
                        is CoreValueResult.Success -> persistenceState = result.value
                        // The host refused: say so instead of leaving the toggle silently unchanged.
                        is CoreValueResult.Failure -> picker.showDialog(
                            ComposerAttachDialogState(
                                title = ComposerAttachText.Res(R.string.a8_composer_menu_persistence),
                                message = ComposerAttachText.Raw(result.message),
                            ),
                        )
                    }
                }
            }
        }
    }

    Box(modifier = modifier) {
        ComposerPlusButton(
            enabled = !disabled,
            onClick = { menuExpanded = true },
        )
        ComposerAttachmentDropdownMenu(
            expanded = menuExpanded,
            items = menuItems,
            onDismissRequest = { menuExpanded = false },
            onSelectAction = ::onSelectAction,
            onAddSecret = onAddSecret?.let { open ->
                {
                    menuExpanded = false
                    open()
                }
            },
        )
    }
}
