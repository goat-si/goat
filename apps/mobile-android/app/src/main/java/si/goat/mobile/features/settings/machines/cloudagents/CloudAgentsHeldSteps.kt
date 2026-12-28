package si.goat.mobile.features.settings.machines.cloudagents

import android.content.Context
import java.security.MessageDigest
import org.json.JSONObject

/** Where the phone keeps the open start of one computer. */
internal interface CloudStartMemory {
    var text: String?

    class Preferences(context: Context, private val environmentId: String) : CloudStartMemory {
        private val preferences = context.applicationContext.getSharedPreferences("goat_cloud_open_starts", Context.MODE_PRIVATE)

        // Written before the request goes out, so an app that ends right after it still knows the start.
        override var text: String?
            get() = preferences.getString(environmentId, null)
            set(value) {
                preferences.edit().putString(environmentId, value).commit()
            }
    }
}

/**
 * The steps without a definite answer, by session of one computer. They outlive the page, so a step that is tried after the page was closed uses its
 * old request id. A start also outlives the app, because it can cost money. Used on the main thread only.
 */
internal class CloudAgentsHeldSteps(private val memory: CloudStartMemory? = null) {
    /** [outcome] is the shared core's word for it. */
    data class Step(val requestId: String, val outcome: String, val sentAtMs: Long)

    /** [print] tells whether a new start is the same one. The text of the task is not kept. */
    data class Start(val print: String, val requestId: String, val outcome: String) {
        fun write(): String = JSONObject().put("print", print).put("requestId", requestId).put("outcome", outcome).toString()

        companion object {
            fun read(text: String): Start? = runCatching {
                JSONObject(text).let { Start(it.getString("print"), it.getString("requestId"), it.getString("outcome")) }
            }.getOrNull()
        }
    }

    val steps = HashMap<CloudAgentStep.Act, Step>()

    /** The one start without a definite answer. It is given up when an answer comes or when the person starts another one. */
    var start: Start? = memory?.text?.let(Start::read)
        set(value) {
            field = value
            memory?.text = value?.write()
        }

    companion object {
        private val byComputer = HashMap<String, CloudAgentsHeldSteps>()

        fun of(environmentId: String, context: Context): CloudAgentsHeldSteps =
            byComputer.getOrPut(environmentId) { CloudAgentsHeldSteps(CloudStartMemory.Preferences(context, environmentId)) }

        fun print(request: JSONObject): String =
            MessageDigest.getInstance("SHA-256").digest(request.toString().toByteArray()).joinToString("") { "%02x".format(it) }
    }
}
