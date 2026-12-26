package com.digitalku.focusflow.core

import android.content.Context
import android.os.Build
import android.provider.Settings
import com.digitalku.focusflow.BuildConfig
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonObjectBuilder
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

class CoreError(message: String) : Exception(message)

val json = Json {
    ignoreUnknownKeys = true
    coerceInputValues = true
}

/** One JSON command to the Rust core, off the main thread. All rules live there. */
class Core(context: Context) {
    private val app = context.applicationContext

    private val opened: Unit by lazy {
        val name = Settings.Global.getString(app.contentResolver, Settings.Global.DEVICE_NAME)
            ?: Build.MODEL
        answer(Native.open(app.filesDir.resolve("data").path, name, BuildConfig.VERSION_NAME))
        Unit
    }

    suspend fun call(cmd: String, args: JsonObjectBuilder.() -> Unit = {}): JsonElement =
        withContext(Dispatchers.IO) {
            opened
            answer(Native.call(buildJsonObject { put("cmd", cmd); args() }.toString()))
        }

    suspend inline fun <reified T> get(
        cmd: String,
        noinline args: JsonObjectBuilder.() -> Unit = {},
    ): T = json.decodeFromJsonElement(call(cmd, args))

    private fun answer(text: String): JsonElement {
        val o = json.parseToJsonElement(text) as JsonObject
        o["error"]?.let { throw CoreError(it.jsonPrimitive.content) }
        return o.getValue("ok")
    }
}
