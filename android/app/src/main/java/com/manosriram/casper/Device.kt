package com.manosriram.casper

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.Uri
import android.os.Build
import android.os.IBinder
import android.provider.CallLog
import android.provider.Settings
import android.provider.Telephony
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.IOException
import java.time.Instant
import java.time.ZoneId

/** What this phone can tell casper's agents: its texts, calls and notifications. Nothing here sends or changes anything. */
object Device {
    class Denied(what: String) : Exception("$what access isn't granted on the phone. Grant it in the casper app's Settings.")

    /** What this phone is called, such as `Pixel 9`. */
    fun name(context: Context): String =
        Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME)?.takeIf { it.isNotBlank() } ?: Build.MODEL

    fun granted(context: Context, permission: String) = context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED

    fun hearsNotifications(context: Context) =
        Settings.Secure.getString(context.contentResolver, "enabled_notification_listeners").orEmpty().contains(context.packageName)

    fun answer(context: Context, what: String, args: JSONObject): JSONArray = when (what) {
        "sms" -> sms(context, args)
        "calls" -> calls(context, args)
        "notifications" -> notifications(context, args)
        else -> throw IOException("The phone doesn't know how to answer $what.")
    }

    private fun time(ms: Long) = Instant.ofEpochMilli(ms).atZone(ZoneId.systemDefault()).toOffsetDateTime().withNano(0).toString()
    private fun limit(a: JSONObject) = a.optInt("limit", 20).coerceIn(1, 50)
    private fun since(a: JSONObject) = System.currentTimeMillis() - a.optDouble("days", 7.0).coerceIn(0.0, 365.0).times(86_400_000).toLong()

    /** Rows of `uri` since `from`, newest first, as `row` makes them, skipping those it returns null for. */
    private fun rows(context: Context, uri: Uri, columns: Array<String>, date: String, from: Long, max: Int, row: (android.database.Cursor) -> JSONObject?) =
        JSONArray().also { out ->
            context.contentResolver.query(uri, columns, "$date >= ?", arrayOf(from.toString()), "$date DESC")?.use { c ->
                while (out.length() < max && c.moveToNext()) row(c)?.let(out::put)
            }
        }

    private fun matches(query: String, vararg fields: String?) = query.isEmpty() || fields.any { it?.contains(query, ignoreCase = true) == true }

    private fun sms(context: Context, a: JSONObject): JSONArray {
        if (!granted(context, Manifest.permission.READ_SMS)) throw Denied("SMS")
        val q = a.optString("query")
        val columns = arrayOf(Telephony.Sms.ADDRESS, Telephony.Sms.BODY, Telephony.Sms.DATE, Telephony.Sms.TYPE)
        return rows(context, Telephony.Sms.CONTENT_URI, columns, Telephony.Sms.DATE, since(a), limit(a)) { c ->
            val (from, text) = c.getString(0) to c.getString(1)
            if (!matches(q, from, text)) return@rows null
            val sent = c.getInt(3) == Telephony.Sms.MESSAGE_TYPE_SENT
            JSONObject().put(if (sent) "to" else "from", from).put("text", text).put("time", time(c.getLong(2)))
        }
    }

    private fun calls(context: Context, a: JSONObject): JSONArray {
        if (!granted(context, Manifest.permission.READ_CALL_LOG)) throw Denied("Call log")
        val q = a.optString("query")
        val columns = arrayOf(CallLog.Calls.NUMBER, CallLog.Calls.CACHED_NAME, CallLog.Calls.TYPE, CallLog.Calls.DATE, CallLog.Calls.DURATION)
        return rows(context, CallLog.Calls.CONTENT_URI, columns, CallLog.Calls.DATE, since(a), limit(a)) { c ->
            val (number, name) = c.getString(0) to c.getString(1)
            if (!matches(q, number, name)) return@rows null
            val kind = when (c.getInt(2)) {
                CallLog.Calls.INCOMING_TYPE -> "incoming"
                CallLog.Calls.OUTGOING_TYPE -> "outgoing"
                CallLog.Calls.MISSED_TYPE -> "missed"
                CallLog.Calls.REJECTED_TYPE -> "rejected"
                CallLog.Calls.BLOCKED_TYPE -> "blocked"
                else -> "other"
            }
            JSONObject().put("number", number).put("name", name ?: JSONObject.NULL).put("kind", kind)
                .put("time", time(c.getLong(3))).put("seconds", c.getLong(4))
        }
    }

    private fun notifications(context: Context, a: JSONObject): JSONArray {
        if (!hearsNotifications(context)) throw Denied("Notification")
        val q = a.optString("query")
        val from = System.currentTimeMillis() - a.optDouble("hours", 24.0).coerceIn(0.0, 24.0 * 30).times(3_600_000).toLong()
        val all = synchronized(Listener.heard) { Listener.heard.toList() }
        return JSONArray(
            all.asReversed().filter { it.optLong("at") >= from && matches(q, it.optString("app"), it.optString("title"), it.optString("text")) }
                .take(limit(a)).map { JSONObject(it.toString()).apply { put("time", time(optLong("at"))); remove("at"); remove("key") } },
        )
    }
}

/** Remembers the notifications it hears, as the system keeps no history an app can read. */
class Listener : NotificationListenerService() {
    companion object {
        // ponytail: in memory, so it forgets on restart. Keep it on disk if agents need older ones.
        val heard = ArrayDeque<JSONObject>()
    }

    override fun onListenerConnected() {
        activeNotifications?.sortedBy { it.postTime }?.forEach(::keep)
    }

    override fun onNotificationPosted(sbn: StatusBarNotification) = keep(sbn)

    private fun keep(sbn: StatusBarNotification) {
        if (sbn.packageName == packageName || sbn.notification.flags and Notification.FLAG_GROUP_SUMMARY != 0) return
        val extras = sbn.notification.extras
        val app = runCatching { packageManager.getApplicationLabel(packageManager.getApplicationInfo(sbn.packageName, 0)).toString() }.getOrDefault(sbn.packageName)
        val seen = JSONObject().put("key", sbn.key).put("app", app).put("at", sbn.postTime)
            .put("title", extras.getCharSequence(Notification.EXTRA_TITLE)?.toString().orEmpty())
            .put("text", (extras.getCharSequence(Notification.EXTRA_BIG_TEXT) ?: extras.getCharSequence(Notification.EXTRA_TEXT))?.toString().orEmpty())
        synchronized(heard) {
            heard.removeAll { it.optString("key") == sbn.key && it.optString("text") == seen.optString("text") }
            heard.addLast(seen)
            while (heard.size > 300) heard.removeFirst()
        }
    }
}

/** Keeps the bridge to casper open while the app is closed, and answers what casper's agents ask. */
class BridgeService : Service() {
    companion object {
        /** Whether it's connected to casper right now. */
        var connected by mutableStateOf(false); private set
        var running by mutableStateOf(false); private set

        fun start(context: Context) = context.startForegroundService(Intent(context, BridgeService::class.java))
        fun stop(context: Context) = context.stopService(Intent(context, BridgeService::class.java))
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (running) return START_STICKY
        running = true
        Casper.load(applicationContext)
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel("bridge", "Device Bridge", NotificationManager.IMPORTANCE_MIN))
        val shown = Notification.Builder(this, "bridge").setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
            .setContentTitle("Answering casper").setContentText("Agents can read what you allowed in Settings.").setOngoing(true).build()
        startForeground(1, shown, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        scope.launch {
            while (isActive) {
                try {
                    listen()
                } catch (_: IOException) {
                }
                connected = false
                delay(5000)
            }
        }
        return START_STICKY
    }

    override fun onDestroy() {
        scope.cancel()
        running = false
        connected = false
    }

    /** Reads casper's questions until the stream ends. Cancelled, it hangs up at once. */
    private suspend fun listen() = coroutineScope {
        val c = Casper.open("GET", "/api/bridge?name=" + Uri.encode(Device.name(this@BridgeService)))
        c.readTimeout = 45_000
        val hangUp = launch { try { awaitCancellation() } finally { c.disconnect() } }
        try {
            withContext(Dispatchers.IO) {
                if (c.responseCode != 200) throw IOException(Casper.error(c))
                c.inputStream.bufferedReader().useLines { lines ->
                    for (line in lines) {
                        val j = runCatching { JSONObject(line) }.getOrNull() ?: continue
                        withContext(Dispatchers.Main) { connected = true }
                        if (j.optString("type") == "ask") launch(Dispatchers.IO) { reply(j) }
                    }
                }
            }
        } finally {
            hangUp.cancel()
        }
    }

    private fun reply(ask: JSONObject) {
        val said = try {
            JSONObject().put("result", Device.answer(this, ask.optString("what"), ask.optJSONObject("args") ?: JSONObject()))
        } catch (e: Exception) {
            JSONObject().put("error", e.message ?: "The phone couldn't answer.")
        }
        runCatching { Casper.call("POST", "/api/bridge/${ask.getLong("id")}", said) }
    }
}
