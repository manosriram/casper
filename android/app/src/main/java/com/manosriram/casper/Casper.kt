package com.manosriram.casper

import android.content.Context
import android.content.SharedPreferences
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL

/** A thread, as casper on the Mac sums it up. `status` is `permission`, `working` or `idle`. */
data class ThreadInfo(
    val id: Long, val title: String, val folder: String, val provider: String, val model: String,
    val machine: Long, val machineName: String, val status: String, val parent: Long?, val away: Boolean,
) {
    constructor(j: JSONObject) : this(
        j.getLong("id"), j.optString("title"), j.optString("folder"), j.optString("provider"), j.optString("model"),
        j.optLong("machine"), j.optString("machine_name"), j.optString("status"),
        if (j.isNull("parent")) null else j.optLong("parent"), j.optBoolean("away"),
    )
}

/** One entry in a thread. `kind` is `user`, `text`, `tool`, `permission`, `handoff` or `note`. */
data class Item(val id: Long, val kind: String, val open: Boolean, val body: JSONObject, val text: String) {
    constructor(j: JSONObject) : this(
        j.getLong("id"), j.optString("kind"), j.optBoolean("open"), j.optJSONObject("body") ?: JSONObject(),
        j.optJSONObject("body")?.optString("text").orEmpty(),
    )
}

data class Machine(val id: Long, val name: String, val local: Boolean)
data class Model(val id: String, val name: String, val alias: String)
data class Cli(val id: String, val name: String, val models: List<Model>)

private fun <T> JSONArray?.map(f: (JSONObject) -> T): List<T> =
    if (this == null) emptyList() else (0 until length()).map { f(getJSONObject(it)) }

/** The connection to casper on the Mac, and what it has told us. Everything here is read and changed on the main thread. */
object Casper {
    var host by mutableStateOf<String?>(null); private set
    private var code = ""
    /** Whether the event stream is up. */
    var connected by mutableStateOf(false); private set
    /** The last thing that went wrong, to show for a moment. */
    var problem by mutableStateOf<String?>(null)
    val threads = mutableStateListOf<ThreadInfo>()
    /** The open thread, or `null` on New Thread. */
    var current by mutableStateOf<Long?>(null); private set
    val items = mutableStateListOf<Item>()
    var machines by mutableStateOf(listOf<Machine>()); private set
    var clis by mutableStateOf(listOf<Cli>()); private set

    lateinit var prefs: SharedPreferences; private set
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private var follow: Job? = null

    /** Reads the pairing, and follows the threads. */
    fun init(context: Context) {
        val first = !::prefs.isInitialized
        load(context)
        if (first && host != null) connect()
    }

    /** Only reads the pairing. Device Bridge needs nothing else, and runs without the app. */
    fun load(context: Context) {
        if (::prefs.isInitialized) return
        prefs = context.getSharedPreferences("casper", Context.MODE_PRIVATE)
        host = prefs.getString("host", null)
        code = prefs.getString("code", "").orEmpty()
    }

    val thread: ThreadInfo? get() = threads.firstOrNull { it.id == current }

    /** Checks the address and code, and keeps them if casper takes them. Returns what went wrong. */
    suspend fun pair(address: String, pairing: String): String? {
        val (h, c) = address.trim() to pairing.trim().uppercase()
        return try {
            val found = withContext(Dispatchers.IO) { call(h, c, "GET", "/api/machines") }
            prefs.edit().putString("host", h).putString("code", c).apply()
            host = h; code = c
            took(found)
            connect()
            null
        } catch (e: IOException) {
            e.message ?: "Couldn't reach casper."
        }
    }

    fun unpair() {
        follow?.cancel()
        prefs.edit().remove("host").remove("code").apply()
        host = null; code = ""; connected = false
        threads.clear(); items.clear(); current = null
    }

    fun open(id: Long?) {
        if (id == current && follow != null) return
        current = id
        items.clear()
        connect()
    }

    private fun connect() {
        follow?.cancel()
        val id = current
        follow = scope.launch {
            while (isActive) {
                try {
                    if (clis.isEmpty()) took(io("GET", "/api/machines"))
                    stream(id)
                } catch (e: IOException) {
                    if (!isActive) break // switched threads or unpaired
                    if (connected) problem = "Lost casper on ${host}. Trying again…"
                }
                connected = false
                delay(2000)
            }
        }
    }

    private fun took(found: JSONObject) {
        machines = found.optJSONArray("machines").map { Machine(it.getLong("id"), it.optString("name"), it.optBoolean("local")) }
        clis = found.optJSONArray("clis").map { c ->
            Cli(c.optString("id"), c.optString("name"), c.optJSONArray("models").map { Model(it.optString("id"), it.optString("name"), it.optString("alias")) })
        }
    }

    /** Reads the event stream until it ends. Ended from another thread, the blocked read fails at once. */
    private suspend fun stream(id: Long?) = coroutineScope {
        val c = open("GET", "/api/events" + (id?.let { "?thread=$it" } ?: ""))
        c.readTimeout = 45_000 // casper pings every 20 s
        val hangUp = launch { try { awaitCancellation() } finally { c.disconnect() } }
        try {
            read(c, id)
        } finally {
            hangUp.cancel()
        }
    }

    private suspend fun read(c: HttpURLConnection, id: Long?) {
        withContext(Dispatchers.IO) {
            if (c.responseCode != 200) throw IOException(error(c))
            c.inputStream.bufferedReader().useLines { lines ->
                for (line in lines) {
                    if (line.isBlank()) continue
                    val j = JSONObject(line)
                    withContext(Dispatchers.Main) { if (current == id) apply(j) }
                }
            }
        }
    }

    private fun apply(j: JSONObject) {
        connected = true
        when (j.optString("type")) {
            "threads" -> { threads.clear(); threads.addAll(j.optJSONArray("threads").map(::ThreadInfo)) }
            "items" -> { items.clear(); items.addAll(j.optJSONArray("items").map(::Item)) }
            "status" -> put(ThreadInfo(j.getJSONObject("thread")))
            "item" -> {
                val item = Item(j.getJSONObject("item"))
                when (val at = items.indexOfFirst { it.id == item.id }) {
                    -1 -> items.add(item)
                    else -> items[at] = item
                }
            }
            "text" -> {
                val at = items.indexOfFirst { it.id == j.optLong("id") }
                if (at >= 0) items[at] = items[at].let { it.copy(text = it.text + j.optString("delta")) }
            }
        }
    }

    /** A thread that's new or starts working goes to the top. Otherwise it stays where it is. */
    private fun put(t: ThreadInfo) {
        val at = threads.indexOfFirst { it.id == t.id }
        if (at >= 0 && (threads[at].status != "idle" || t.status == "idle")) threads[at] = t
        else {
            if (at >= 0) threads.removeAt(at)
            threads.add(0, t)
        }
    }

    // ---------- Calls ----------

    /** Runs `f` off the main thread, then `then` with its answer, or shows what went wrong. */
    private fun act(f: suspend () -> JSONObject, then: (JSONObject) -> Unit = {}) = scope.launch {
        try {
            then(f())
        } catch (e: IOException) {
            problem = e.message ?: "Couldn't reach casper."
        }
    }

    fun send(id: Long, text: String) = act({ io("POST", "/api/threads/$id/messages", JSONObject().put("text", text)) })

    fun answer(id: Long, item: Long, allow: Boolean) =
        act({ io("POST", "/api/threads/$id/answer", JSONObject().put("item", item).put("allow", allow)) })

    fun stop(id: Long) = act({ io("POST", "/api/threads/$id/stop") })

    fun create(text: String, cli: String, model: String, machine: Long, folder: String) = act(
        {
            val body = JSONObject().put("text", text).put("provider", cli).put("model", model).put("machine", machine).put("folder", folder)
            io("POST", "/api/threads", body)
        },
    ) { j -> ThreadInfo(j).let { put(it); open(it.id) } }

    /** Opens Live Preview for a thread: the address to load and what to call it, or what went wrong. */
    suspend fun preview(id: Long, port: Int? = null): Result<Pair<String, String>> = try {
        val j = io("POST", "/api/threads/$id/preview", JSONObject().apply { if (port != null) put("port", port) })
        Result.success(j.getString("url") to j.optString("display"))
    } catch (e: IOException) {
        Result.failure(e)
    }

    private suspend fun io(method: String, path: String, body: JSONObject? = null) =
        withContext(Dispatchers.IO) { call(host ?: throw IOException("Not paired."), code, method, path, body) }

    fun open(method: String, path: String) = connection(host ?: throw IOException("Not paired."), code, method, path)

    private fun connection(host: String, code: String, method: String, path: String): HttpURLConnection {
        val base = if (':' in host) host else "$host:7420"
        return (URL("http://$base$path").openConnection() as HttpURLConnection).apply {
            requestMethod = method
            connectTimeout = 5_000
            readTimeout = 30_000
            setRequestProperty("Authorization", "Bearer $code")
        }
    }

    fun call(method: String, path: String, body: JSONObject? = null) = call(host ?: throw IOException("Not paired."), code, method, path, body)

    private fun call(host: String, code: String, method: String, path: String, body: JSONObject? = null): JSONObject {
        val c = connection(host, code, method, path)
        try {
            if (body != null) {
                c.doOutput = true
                c.setRequestProperty("Content-Type", "application/json")
                c.outputStream.use { it.write(body.toString().toByteArray()) }
            }
            if (c.responseCode !in 200..299) throw IOException(error(c))
            return JSONObject(c.inputStream.bufferedReader().readText())
        } catch (e: IOException) {
            throw if (e.message.isNullOrBlank() || e is java.net.ConnectException || e is java.net.SocketTimeoutException)
                IOException("Couldn't reach casper at $host. Is the Phone switch on, and this phone on Tailscale?") else e
        } finally {
            c.disconnect()
        }
    }

    fun error(c: HttpURLConnection): String {
        val said = c.errorStream?.bufferedReader()?.readText().orEmpty()
        return runCatching { JSONObject(said).getString("error") }.getOrDefault("casper answered ${c.responseCode}.")
    }

    /** The name casper has for a model, such as `Opus`. Threads can name it by its alias, such as `opus`. */
    fun modelName(cli: String, model: String) =
        clis.firstOrNull { it.id == cli }?.models?.firstOrNull { it.id == model || it.alias == model }?.name ?: model
}
