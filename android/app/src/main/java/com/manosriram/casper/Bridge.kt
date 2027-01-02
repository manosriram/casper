package com.manosriram.casper

import android.Manifest
import android.content.Intent
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.LifecycleResumeEffect

/** The pairing with casper, and Device Bridge: what agents on your machines can read on this phone. */
@Composable
fun BridgeScreen(back: () -> Unit) {
    val context = LocalContext.current
    // Permissions change in the system's settings, so look again whenever the app comes back.
    var looked by remember { mutableIntStateOf(0) }
    LifecycleResumeEffect(Unit) { looked++; onPauseOrDispose {} }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { looked++ }
    var on by remember { mutableStateOf(Casper.prefs.getBoolean("bridge", false)) }
    fun set(yes: Boolean) {
        on = yes
        Casper.prefs.edit().putBoolean("bridge", yes).apply()
        if (yes) {
            // Without it, the ongoing notification that keeps the bridge alive can't show.
            if (Build.VERSION.SDK_INT >= 33 && !Device.granted(context, Manifest.permission.POST_NOTIFICATIONS)) {
                ask.launch(arrayOf(Manifest.permission.POST_NOTIFICATIONS))
            }
            BridgeService.start(context)
        } else BridgeService.stop(context)
    }
    val (sms, calls, heard) = looked.let {
        Triple(Device.granted(context, Manifest.permission.READ_SMS), Device.granted(context, Manifest.permission.READ_CALL_LOG), Device.hearsNotifications(context))
    }
    Column(Modifier.fillMaxSize().background(Tok.bg)) {
        Row(Modifier.heightIn(56.dp).padding(start = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Tap(I.back, "Back", onClick = back)
            T("Settings", Modifier.padding(start = 4.dp), 16.sp, weight = Medium)
        }
        Column(Modifier.verticalScroll(rememberScrollState()).padding(20.dp, 8.dp)) {
            Heading("casper")
            Line(I.node, Casper.host.orEmpty(), if (Casper.connected) "${Casper.threads.size} threads" else "Can't reach casper right now.") {
                Button("Unpair") {
                    set(false)
                    Casper.unpair()
                    back()
                }
            }
            Heading("Device Bridge")
            Line(null, "Answer as @${Device.name(context)}", "Agents on your machines can read what you allow below. They can't send or change anything.") {
                Switch(
                    on, ::set,
                    colors = SwitchDefaults.colors(
                        checkedTrackColor = Tok.switchOn, checkedThumbColor = Color.White,
                        uncheckedTrackColor = Tok.ctl, uncheckedThumbColor = Color.White, uncheckedBorderColor = Color.Transparent,
                    ),
                )
            }
            // Kept visible but dimmed while the bridge is off. Access can still be granted ahead of time.
            Column(Modifier.alpha(if (on) 1f else .45f)) {
                Heading("Access")
                Line(I.sms, "SMS", if (sms) null else "Missing. Texts can't be read.") {
                    if (sms) Granted() else Button("Grant") { ask.launch(arrayOf(Manifest.permission.READ_SMS)) }
                }
                Line(I.call, "Call log", if (calls) null else "Missing. Calls can't be read.") {
                    if (calls) Granted() else Button("Grant") { ask.launch(arrayOf(Manifest.permission.READ_CALL_LOG)) }
                }
                Line(I.bell, "Notifications", if (heard) "Only those that arrive from now on" else "Missing. Notifications can't be read.") {
                    if (heard) Granted() else Button("Grant") { context.startActivity(Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS)) }
                }
                Line(I.run, "Background service", "Stays reachable when the app is closed") {
                    when {
                        BridgeService.connected -> Said(Dot.On, "Connected")
                        BridgeService.running -> Said(Dot.Off, "Connecting…")
                        else -> Said(Dot.Off, "Off")
                    }
                }
            }
        }
    }
}

@Composable
private fun Heading(text: String) = T(text, Modifier.padding(top = 24.dp, bottom = 4.dp), 13.sp, Tok.fg2)

@Composable
private fun Line(icon: ImageVector?, title: String, note: String? = null, end: @Composable () -> Unit) {
    Row(Modifier.heightIn(56.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        if (icon != null) Ico(icon, Tok.fg2, 20.dp)
        Column(Modifier.weight(1f).padding(vertical = 8.dp)) {
            T(title, weight = Medium)
            if (note != null) T(note, Modifier.padding(top = 2.dp), 12.sp, Tok.fg2)
        }
        end()
    }
}

@Composable
private fun Granted() = Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
    Ico(I.check, Tok.ok, 14.dp)
    T("Granted", size = 13.sp, color = Tok.fg2)
}

@Composable
private fun Said(dot: Dot, text: String) = Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
    StatusDot(dot)
    T(text, size = 13.sp, color = Tok.fg2)
}
