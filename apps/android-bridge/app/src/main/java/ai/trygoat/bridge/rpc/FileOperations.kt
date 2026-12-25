package ai.trygoat.bridge.rpc

import ai.trygoat.bridge.files.IncomingFile
import ai.trygoat.bridge.files.ShareInbox
import org.json.JSONArray
import org.json.JSONObject
import java.util.Base64

/** The file operations of the protocol. [requireAllowed] throws when control or the lock of the phone stop them. */
class FileOperations(private val inbox: ShareInbox, private val incoming: IncomingFile) {
    fun list(): JSONObject {
        val files = inbox.list().map {
            JSONObject().put("id", it.id).put("name", it.name).put("size", it.size).put("sha256", it.sha256).put("sharedAtMs", it.sharedAtMs)
        }
        return JSONObject().put("files", JSONArray(files))
    }

    fun read(params: JSONObject): JSONObject {
        val offset = params.requiredInt("offset").toLong()
        val (file, bytes) = inbox.chunk(params.requiredString("id", 32), offset, MAX_READ_BYTES)
        return JSONObject()
            .put("size", file.size)
            .put("sha256", file.sha256)
            .put("dataBase64", Base64.getEncoder().encodeToString(bytes))
    }

    fun remove(params: JSONObject): JSONObject {
        inbox.remove(params.requiredString("id", 32))
        return JSONObject()
    }

    fun put(params: JSONObject, requireAllowed: () -> Unit): JSONObject {
        val id = params.requiredString("transferId", 32)
        val offset = params.requiredInt("offset").toLong()
        val data = params.optionalString("dataBase64", (MAX_PUT_BYTES + 2) / 3 * 4).orEmpty()
        val bytes = runCatching { Base64.getDecoder().decode(data) }.getOrNull()
            ?: throw BridgeException(ErrorCode.INVALID_PARAMS, "dataBase64 is not valid.")
        requireAllowed()
        if (offset == 0L) {
            incoming.begin(id, params.requiredString("name", 1024), params.requiredInt("size").toLong(), params.requiredString("sha256", 64))
        }
        val step = incoming.append(id, offset, bytes, requireAllowed)
        return JSONObject().put("received", step.received).putOpt("savedAs", step.savedAs)
    }

    companion object {
        const val MAX_READ_BYTES = 1024 * 1024

        /** Fits a request of [BridgeProtocol.MAX_REQUEST_CHARS] once it is written as text. */
        const val MAX_PUT_BYTES = 128 * 1024
    }
}
