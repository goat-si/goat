package si.goat.mobile.core.rpc

import java.util.UUID
import si.goat.mobile.features.devtools.CoreValueResult

const val HOST_CALL_NOT_ATTACHED = "This action needs the live GOAT host connection, which is not attached yet."

fun <T> hostCallNotAttached(): CoreValueResult<T> = CoreValueResult.Failure(HOST_CALL_NOT_ATTACHED, isUnavailable = true)

internal fun freshCid(): String = "crq-${UUID.randomUUID()}"
