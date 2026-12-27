package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.projectServerFailureKind as nativeProjectServerFailureKind
import expo.modules.goatpenrs.core.projectServerLogsJson as nativeProjectServerLogsJson
import expo.modules.goatpenrs.core.projectServerRequestJson as nativeProjectServerRequestJson
import expo.modules.goatpenrs.core.projectServersAvailableJson as nativeProjectServersAvailableJson
import expo.modules.goatpenrs.core.projectServersJson as nativeProjectServersJson

/** The project server rules of the shared core (goat2-client-core domains/project_servers). */
internal object DirectProjectServersUniFfi {
    fun isAvailable(hostStatusJson: String): Boolean = nativeProjectServersAvailableJson(hostStatusJson)

    fun request(stepJson: String): String = nativeProjectServerRequestJson(stepJson)

    fun project(replyJson: String, canOperate: Boolean, canWriteSettings: Boolean): String =
        nativeProjectServersJson(replyJson, canOperate, canWriteSettings)

    fun logs(replyJson: String): String = nativeProjectServerLogsJson(replyJson)

    fun failure(code: String?): String = nativeProjectServerFailureKind(code)
}
