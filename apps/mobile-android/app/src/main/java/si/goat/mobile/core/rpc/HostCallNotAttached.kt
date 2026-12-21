package si.goat.mobile.core.rpc

import si.goat.mobile.features.devtools.CoreValueResult

/**
 * The answer of a host call the live client (M3-INT) has not attached yet. Lane screens show it as an
 * unavailable state; it is never a fake success.
 */
const val HOST_CALL_NOT_ATTACHED = "This action needs the live GOAT host connection, which is not attached yet."

fun <T> hostCallNotAttached(): CoreValueResult<T> = CoreValueResult.Failure(HOST_CALL_NOT_ATTACHED, isUnavailable = true)
