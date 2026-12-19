package expo.modules.goatnativecontrols

import androidx.fragment.app.FragmentActivity
import expo.modules.kotlin.Promise
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import si.goat.mobile.platform.ApprovalSigningCallback
import si.goat.mobile.platform.GoatApprovalSigningCore

/** Thin Expo adapter over :goat-platform-core's [GoatApprovalSigningCore]. */
class GoatApprovalSigningModule : Module() {
  private val core = GoatApprovalSigningCore()

  private fun <T> promiseCallback(promise: Promise): ApprovalSigningCallback<T> =
    object : ApprovalSigningCallback<T> {
      override fun onSuccess(result: T) = promise.resolve(result)
      override fun onError(code: String, message: String, cause: Throwable?) = promise.reject(code, message, cause)
    }

  override fun definition() = ModuleDefinition {
    Name("GoatApprovalSigning")

    AsyncFunction("getApprovalSigningKeyStatus") { promise: Promise ->
      core.getStatusAsync(appContext.reactContext, promiseCallback(promise))
    }
    AsyncFunction("provisionApprovalSigningKey") { reason: String, promise: Promise ->
      core.provisionAsync(
        appContext.reactContext,
        appContext.currentActivity as? FragmentActivity,
        reason,
        promiseCallback(promise),
      )
    }
    AsyncFunction("signApprovalTranscript") { transcriptBase64Url: String, reason: String, promise: Promise ->
      core.signTranscriptAsync(
        appContext.reactContext,
        appContext.currentActivity as? FragmentActivity,
        transcriptBase64Url,
        reason,
        promiseCallback(promise),
      )
    }
    AsyncFunction("resetApprovalSigningKey") { promise: Promise ->
      core.resetAsync(
        appContext.reactContext,
        object : ApprovalSigningCallback<Unit> {
          override fun onSuccess(result: Unit) = promise.resolve(null)
          override fun onError(code: String, message: String, cause: Throwable?) = promise.reject(code, message, cause)
        },
      )
    }
  }
}
