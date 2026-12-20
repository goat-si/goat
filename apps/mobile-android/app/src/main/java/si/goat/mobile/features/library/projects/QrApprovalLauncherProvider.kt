package si.goat.mobile.features.library.projects

import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.library.projects.signing.AndroidBiometricApprovalSigner
import si.goat.mobile.features.pairing.flow.ClassifiedPairingInput
import si.goat.mobile.features.pairing.flow.LocalQrApprovalLauncher
import si.goat.mobile.features.pairing.flow.QrApprovalLaunch
import si.goat.mobile.features.pairing.flow.QrApprovalLauncher

/**
 * Plain, unit-testable [QrApprovalLauncher] connecting lane A5's pairing scanner
 * ([LocalQrApprovalLauncher]) to Wave 12G's approval sheet state machine
 * ([CloudAndProjectsViewModel.scanQr]).
 *
 * Mirrors RN `classifyApproveQrPayload` (`packages/shared/src/qrApproval.ts:681-746`),
 * `classifyPairingInput` (`apps/mobile/src/features/connection/pairingClipboard.ts:184-206`),
 * and `ConnectionsNewRouteScreen` (`apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx:193,557-567,992-997`):
 * - Valid mesh-join or temp-web QR starts the approval flow on [viewModel] and returns
 *   [QrApprovalLaunch.Opened]. Only one approval sheet is open at a time: while [isSheetOpen]
 *   is true, a subsequent valid launch leaves the active sheet undisturbed until it is dismissed.
 * - Expired mesh-join or temp-web QR returns [QrApprovalLaunch.Rejected] with
 *   [ClassifiedPairingInput.ApproveQrExpired] (`web = true` for `web/v1`, `false` for `mesh/v1`)
 *   without touching any active sheet.
 * - Invalid approval QR, blocked external approval deep links (`goat2://approve`, etc.), or
 *   unrecognized text returns [QrApprovalLaunch.Rejected] with
 *   [ClassifiedPairingInput.ApproveQrInvalid].
 */
class QrApprovalSheetLauncher(
    private val viewModel: CloudAndProjectsViewModel,
    private val nowSec: () -> Long = { System.currentTimeMillis() / 1000L },
) : QrApprovalLauncher {

    /** Whether an approval sheet is currently open on [viewModel]. */
    val isSheetOpen: Boolean
        get() = viewModel.uiState.value.qr.phase != QrApprovalPhase.IDLE

    override fun open(raw: String): QrApprovalLaunch =
        when (ApproveQrParser.classify(raw, nowSec())) {
            is ApproveQrClassification.Valid -> {
                if (!isSheetOpen) {
                    viewModel.scanQr(raw)
                }
                QrApprovalLaunch.Opened
            }
            is ApproveQrClassification.Expired ->
                QrApprovalLaunch.Rejected(
                    ClassifiedPairingInput.ApproveQrExpired(web = isWebApprovalPath(raw)),
                )
            is ApproveQrClassification.Invalid, null ->
                QrApprovalLaunch.Rejected(ClassifiedPairingInput.ApproveQrInvalid)
        }
}

/**
 * Extracts the opaque path of an approval QR URI to distinguish `web/v1` from `mesh/v1`
 * for RN's `approve-qr-expired` target (`packages/shared/src/qrApproval.ts:710-742`).
 */
internal fun isWebApprovalPath(raw: String): Boolean {
    val trimmed = raw.trim()
    val colon = trimmed.indexOf(':')
    if (colon <= 0) return false
    val rest = trimmed.substring(colon + 1)
    if (rest.startsWith("//")) return false
    val queryIdx = rest.indexOf('?')
    val path = if (queryIdx >= 0) rest.substring(0, queryIdx) else rest
    return path == ApproveQrParser.WEB_PATH
}

/**
 * App-root provider for [LocalQrApprovalLauncher] and the single [QrApprovalHost] overlay.
 *
 * Creates a [CloudAndProjectsViewModel] backed by [CoreCloudProjectsRepository] and the
 * production [AndroidBiometricApprovalSigner] (platform Keystore + BiometricPrompt seam from
 * `signing/`), provides [QrApprovalSheetLauncher] via [LocalQrApprovalLauncher], renders
 * [content], and hosts [QrApprovalHost] over it while an approval request is active.
 *
 * Lane A1 wraps `GoatNavigationHost` in `WorkspaceShell.kt` with this composable so pushed
 * and form-sheet pairing routes receive [LocalQrApprovalLauncher] and the approval modal sheet
 * displays above them.
 *
 * RN truth: `apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx:193,557-567,992-997`
 * and `apps/mobile/src/features/qr-approval/QrApprovalSheet.tsx:276-786`.
 */
@Composable
fun ProvideQrApprovalLauncher(
    coreClient: GoatCoreClient,
    content: @Composable () -> Unit,
) {
    val context = LocalContext.current
    val viewModel = remember(coreClient, context) {
        CloudAndProjectsViewModel(
            repository = CoreCloudProjectsRepository(coreClient),
            signer = AndroidBiometricApprovalSigner(context),
        )
    }
    DisposableEffect(viewModel) {
        onDispose { viewModel.closeQr() }
    }
    ProvideQrApprovalLauncher(
        viewModel = viewModel,
        content = content,
    )
}

@Composable
internal fun ProvideQrApprovalLauncher(
    viewModel: CloudAndProjectsViewModel,
    nowSec: () -> Long = { System.currentTimeMillis() / 1000L },
    onApproved: ((ApproveQrPayload) -> Unit)? = null,
    content: @Composable () -> Unit,
) {
    val launcher = remember(viewModel, nowSec) {
        QrApprovalSheetLauncher(viewModel = viewModel, nowSec = nowSec)
    }
    CompositionLocalProvider(LocalQrApprovalLauncher provides launcher) {
        content()
        QrApprovalHost(
            scannedQrRaw = null,
            viewModel = viewModel,
            onDismiss = viewModel::closeQr,
            onApproved = onApproved,
        )
    }
}
