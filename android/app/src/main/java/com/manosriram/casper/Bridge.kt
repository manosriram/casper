package com.manosriram.casper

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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** Lets the other machines read this phone's SMS, calls and notifications. */
@Composable
fun BridgeScreen(back: () -> Unit) {
    var on by rememberSaveable { mutableStateOf(true) }
    // ponytail: permission state is pretend. Check and request the real ones when the bridge exists.
    var calls by rememberSaveable { mutableStateOf(false) }
    Column(Modifier.fillMaxSize().background(Tok.bg)) {
        Row(Modifier.heightIn(56.dp).padding(start = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Tap(I.back, "Back", onClick = back)
            T("Device Bridge", Modifier.padding(start = 4.dp), 16.sp, weight = Medium)
        }
        Column(Modifier.verticalScroll(rememberScrollState()).padding(20.dp, 8.dp)) {
            Line(null, "Answer as @pixel-9", "Your other machines can read what you allow below. They cannot send or change anything.") {
                Switch(
                    on, { on = it },
                    colors = SwitchDefaults.colors(
                        checkedTrackColor = Tok.switchOn, checkedThumbColor = Color.White,
                        uncheckedTrackColor = Tok.ctl, uncheckedThumbColor = Color.White, uncheckedBorderColor = Color.Transparent,
                    ),
                )
            }
            // Kept visible but dimmed and inert while the bridge is off.
            Column(Modifier.alpha(if (on) 1f else .45f)) {
                Heading("Access")
                Line(I.sms, "SMS") { Granted() }
                Line(I.call, "Call logs", if (calls) null else "Missing. Calls cannot be read.") {
                    if (calls) Granted() else Button("Grant") { if (on) calls = true }
                }
                Line(I.bell, "Notifications") { Granted() }
                Line(I.run, "Background service", "Stays reachable when the app is closed") { Granted() }
                Heading("Tailscale")
                Line(I.node, "This phone", "pixel-9, 100.64.0.9") { State(Dot.On, "Reachable") }
                Sample.machines.forEach { m ->
                    Line(I.node, m.name) { if (m.online) State(Dot.On, m.latency) else State(Dot.Off, "Offline") }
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
private fun State(dot: Dot, text: String) = Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
    StatusDot(dot)
    T(text, size = 13.sp, color = Tok.fg2)
}
