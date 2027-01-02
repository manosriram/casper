package com.manosriram.casper

import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.rememberDrawerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import kotlinx.coroutines.launch

private val r8 = RoundedCornerShape(8.dp)

/** Chat, with the thread list in a drawer. `cur` is null while writing a new thread. */
@Composable
fun ChatScreen(openSettings: () -> Unit) {
    var cur by remember { mutableStateOf<Thread?>(Sample.threads.first()) }
    var preview by rememberSaveable { mutableStateOf(false) }
    val drawer = rememberDrawerState(DrawerValue.Closed)
    val scope = rememberCoroutineScope()
    fun close() = scope.launch { drawer.close() }
    BackHandler(drawer.isOpen) { close() }

    ModalNavigationDrawer(
        drawerState = drawer,
        drawerContent = {
            ModalDrawerSheet(Modifier.width(304.dp), RectangleShape, drawerContainerColor = Tok.side) {
                ThreadList(
                    cur,
                    onPick = { cur = it; close() },
                    onNew = { cur = null; preview = false; close() },
                    onSettings = { close(); openSettings() },
                )
            }
        },
    ) {
        Column(Modifier.fillMaxSize().background(Tok.bg)) {
            AppBar(cur, preview, { preview = it }) { scope.launch { drawer.open() } }
            val t = cur
            when {
                t == null -> NewThread { cur = it }
                preview -> Preview(t.preview)
                else -> {
                    Stream(t, Modifier.weight(1f))
                    Box(Modifier.padding(12.dp, 8.dp, 12.dp, 4.dp)) {
                        Composer("Reply, or type @", t.cli, t.model, { t.model = it }, t.machine, { t.machine = it }) {
                            t.blocks.add(User(it))
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun AppBar(t: Thread?, preview: Boolean, setPreview: (Boolean) -> Unit, openDrawer: () -> Unit) {
    Row(Modifier.height(56.dp).padding(start = 4.dp, end = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Tap(I.menu, "Threads", onClick = openDrawer)
        Column(Modifier.weight(1f).padding(start = 4.dp)) {
            T(t?.title ?: "New thread", weight = Medium, lines = 1)
            if (t != null) Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                StatusDot(Dot.On)
                T("@${t.machine}", size = 12.sp, color = Tok.fg2, lines = 1)
            }
        }
        if (t != null) Segmented(listOf("Chat", "Preview"), if (preview) 1 else 0) { setPreview(it == 1) }
    }
}

@Composable
fun Segmented(options: List<String>, selected: Int, onSelect: (Int) -> Unit) {
    Row(Modifier.clip(r8).background(Tok.active).padding(2.dp), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
        options.forEachIndexed { i, label ->
            val on = i == selected
            Box(
                Modifier.height(36.dp).clip(RoundedCornerShape(6.dp)).background(if (on) Tok.thumb else Color.Transparent)
                    .clickable(role = Role.Tab) { onSelect(i) }.padding(horizontal = 12.dp),
                Alignment.Center,
            ) { T(label, size = 13.sp, color = if (on) Tok.fg else Tok.fg2) }
        }
    }
}

/** A 48dp touch target around a 16dp icon. */
@Composable
fun Tap(icon: ImageVector, label: String, tint: Color = Tok.fg2, onClick: () -> Unit) {
    Box(
        Modifier.size(48.dp).clip(r8).clickable(role = Role.Button, onClick = onClick).semantics { contentDescription = label },
        Alignment.Center,
    ) { Ico(icon, tint) }
}

// ---------- Drawer ----------

@Composable
private fun ThreadList(cur: Thread?, onPick: (Thread) -> Unit, onNew: () -> Unit, onSettings: () -> Unit) {
    Column(Modifier.fillMaxSize().padding(8.dp, 24.dp)) {
        Item(I.plus, "New Thread", cur == null, onNew)
        val groups = listOf(Status.Wait to "Needs you", Status.Live to "Working", Status.Idle to "Recent")
            .map { (s, l) -> Triple(s, l, Sample.threads.filter { it.status == s }) }.filter { it.third.isNotEmpty() }
        LazyColumn(Modifier.weight(1f).padding(vertical = 4.dp)) {
            groups.forEach { (s, label, rows) ->
                item(key = s) {
                    T(if (s == Status.Idle) label else "$label ${rows.size}", Modifier.padding(8.dp, 12.dp, 8.dp, 4.dp), 12.sp, Tok.fg3)
                }
                items(rows, key = { System.identityHashCode(it) }) { ThreadRow(it, it === cur) { onPick(it) } }
            }
        }
        Item(I.gear, "Settings", false, onSettings)
    }
}

@Composable
private fun Item(icon: ImageVector, label: String, on: Boolean, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().height(52.dp).clip(r8).background(if (on) Tok.active else Color.Transparent)
            .clickable(onClick = onClick).padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Ico(icon, if (on) Tok.fg else Tok.fg2)
        T(label, color = if (on) Tok.fg else Tok.fg2)
    }
}

@Composable
private fun ThreadRow(t: Thread, on: Boolean, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().height(52.dp).clip(r8).background(if (on) Tok.active else Color.Transparent)
            .clickable(onClick = onClick).padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        CliIcon(t.cli)
        Column(Modifier.weight(1f)) {
            T(t.title, color = if (on || t.status != Status.Idle) Tok.fg else Tok.fg2, lines = 1)
            T("@${t.machine}", size = 12.sp, color = if (on) Tok.fg2 else Tok.fg3, lines = 1)
        }
        when (t.status) {
            Status.Wait -> StatusDot(Dot.Wait, Modifier.semantics { contentDescription = "Needs permission" })
            Status.Live -> StatusDot(Dot.Live, Modifier.semantics { contentDescription = "Working" })
            Status.Idle -> Unit
        }
    }
}

// ---------- Stream ----------

@Composable
private fun Stream(t: Thread, modifier: Modifier) {
    // Reversed, so it opens at the newest message and stays there as messages arrive.
    LazyColumn(
        modifier.fillMaxWidth(), reverseLayout = true, contentPadding = PaddingValues(16.dp, 12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.Bottom),
    ) {
        items(t.blocks.asReversed()) { b ->
            when (b) {
                // At most 85% wide, hugging shorter messages.
                is User -> Row(Modifier.fillMaxWidth(), Arrangement.End) {
                    Box(Modifier.fillMaxWidth(.85f), Alignment.CenterEnd) {
                        T(b.text, Modifier.clip(RoundedCornerShape(12.dp)).background(Tok.active).padding(12.dp, 8.dp), 15.sp)
                    }
                }
                is Say -> T(b.text + if (b.streaming && t.status == Status.Live) " ▍" else "", size = 15.sp)
                is Tool -> ToolCard(b)
                is Perm -> when (val ok = t.approved) {
                    null -> PermCard(b, t)
                    else -> Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        Row(Modifier.height(32.dp).padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Ico(if (ok) I.check else I.x, Tok.fg2, 14.dp)
                            T(if (ok) "Approved" else "Denied", size = 13.sp, color = Tok.fg2)
                            T(b.cmd, size = 12.sp, color = Tok.fg2, mono = true, lines = 1)
                        }
                        T(
                            if (ok) "The command finished without errors. Running the checks again to confirm everything still passes ▍"
                            else "Understood, I will leave that alone. Looking for a way to do this without it ▍",
                            size = 15.sp,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun ToolCard(b: Tool) {
    var open by rememberSaveable { mutableStateOf(false) }
    val turn by animateFloatAsState(if (open) 180f else 0f, label = "chev")
    Column(
        Modifier.fillMaxWidth().clip(r8).then(if (open) Modifier.border(1.dp, Tok.line, r8) else Modifier),
    ) {
        Row(
            Modifier.fillMaxWidth().height(48.dp).clip(r8).clickable { open = !open }.padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            val icon = when (b.icon) { "edit" -> I.edit; "spin" -> I.spin; "check" -> I.check; else -> I.file }
            Ico(icon, Tok.fg2, 14.dp)
            T(b.verb, size = 13.sp, color = Tok.fg2)
            T(b.what, Modifier.weight(1f), 12.sp, Tok.fg, mono = true, lines = 1)
            if (b.diff.isNotEmpty()) {
                T("+${b.diff.count { it.second == '+' }}", size = 13.sp, color = Tok.ok)
                T("−${b.diff.count { it.second == '-' }}", size = 13.sp, color = Tok.bad)
            } else if (b.meta.isNotEmpty()) T(b.meta, size = 13.sp, color = Tok.fg2)
            Ico(I.chev, Tok.fg2, 14.dp, Modifier.rotate(turn))
        }
        if (open && b.diff.isNotEmpty()) Column(
            Modifier.fillMaxWidth().background(Tok.bg).horizontalScroll(rememberScrollState()).padding(vertical = 4.dp),
        ) {
            b.diff.forEach { (n, sign, code) ->
                val bg = when (sign) { '+' -> Tok.add; '-' -> Tok.del; else -> Color.Transparent }
                Row(Modifier.background(bg).height(20.dp), verticalAlignment = Alignment.CenterVertically) {
                    T(n, Modifier.width(40.dp).padding(end = 8.dp), 12.sp, Tok.fg3, mono = true)
                    T(if (sign == '-') "−" else sign.toString(), Modifier.width(20.dp), 12.sp, if (sign == '+') Tok.ok else Tok.bad, mono = true)
                    T(code, Modifier.padding(end = 12.dp), 12.sp, mono = true, lines = 1)
                }
            }
        } else if (open) T(b.out, Modifier.padding(30.dp, 4.dp, 12.dp, 12.dp), 12.sp, Tok.fg2, mono = true)
    }
}

@Composable
private fun PermCard(b: Perm, t: Thread) {
    val shape = RoundedCornerShape(12.dp)
    Column(
        Modifier.fillMaxWidth().clip(shape).background(Tok.waitBg).border(1.dp, Tok.waitLine, shape).padding(16.dp)
            .semantics { contentDescription = "Permission request" },
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Ico(I.hand, Tok.wait)
            T("Run this on @${t.machine}?", size = 15.sp, weight = Medium)
        }
        T(b.cmd, Modifier.fillMaxWidth().clip(RoundedCornerShape(6.dp)).background(Tok.bg).padding(8.dp, 4.dp), 12.5.sp, mono = true)
        if (b.why.isNotEmpty()) T(b.why, color = Tok.fg2)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button("Approve", Modifier.weight(1f), primary = true) { t.answer(true) }
            Button("Deny", Modifier.weight(1f)) { t.answer(false) }
        }
    }
}

@Composable
fun Button(label: String, modifier: Modifier = Modifier, primary: Boolean = false, onClick: () -> Unit) {
    Box(
        modifier.height(48.dp).clip(r8)
            .then(if (primary) Modifier.background(Tok.pri) else Modifier.border(1.dp, Tok.ctl, r8))
            .clickable(role = Role.Button, onClick = onClick).padding(horizontal = 16.dp),
        Alignment.Center,
    ) { T(label, size = 15.sp, color = if (primary) Tok.priFg else Tok.fg) }
}

// ---------- Composer ----------

@Composable
private fun Composer(
    hint: String, cli: Cli, model: String, setModel: (String) -> Unit, machine: String, setMachine: (String) -> Unit,
    minHeight: Dp = 44.dp, send: (String) -> Unit,
) {
    var text by rememberSaveable { mutableStateOf("") }
    var focused by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(16.dp)
    fun submit() { text.trim().takeIf { it.isNotEmpty() }?.let { send(it); text = "" } }
    Column(Modifier.fillMaxWidth().clip(shape).background(Tok.raise).border(1.dp, if (focused) Tok.fg3 else Tok.ctl, shape)) {
        BasicTextField(
            text, { text = it },
            Modifier.fillMaxWidth().heightIn(minHeight, 200.dp).padding(16.dp, 12.dp, 16.dp, 4.dp)
                .onFocusChanged { focused = it.isFocused }.semantics { contentDescription = "Message" },
            textStyle = TextStyle(Tok.fg, 16.sp, lineHeight = 24.sp),
            cursorBrush = SolidColor(Tok.live),
            decorationBox = { inner -> Box { if (text.isEmpty()) T(hint, size = 16.sp, color = Tok.fg3); inner() } },
        )
        Row(Modifier.padding(start = 4.dp, end = 4.dp, bottom = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Pick(
                { Ico(I.node, Tok.fg2, 14.dp) }, "@$machine", "Machine",
                Sample.machines.filter { it.online }.map { "@${it.name}" to if (it.agents == 1) "1 agent" else "${it.agents} agents" },
            ) { setMachine(it.removePrefix("@")) }
            Pick({ CliIcon(cli) }, model, "Model", cli.models.map { it to cli.label }, setModel)
            Spacer(Modifier.weight(1f))
            Box(
                Modifier.size(48.dp).clip(r8).clickable(role = Role.Button, onClick = ::submit).semantics { contentDescription = "Send" },
                Alignment.Center,
            ) {
                Box(Modifier.size(36.dp).clip(RoundedCornerShape(10.dp)).background(Tok.pri), Alignment.Center) { Ico(I.up, Tok.priFg) }
            }
        }
    }
}

/** A quiet 48dp picker, like the mockup's `.pick`. Options are (value, hint). */
@Composable
private fun Pick(icon: @Composable () -> Unit, value: String, label: String, options: List<Pair<String, String>>, onPick: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        Row(
            Modifier.height(48.dp).clip(r8).clickable(role = Role.DropdownList) { open = true }.padding(horizontal = 8.dp)
                .semantics { contentDescription = "$label: $value" },
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            icon()
            T(value, size = 13.sp, color = Tok.fg2, lines = 1)
            Ico(I.chev, Tok.fg2, 12.dp)
        }
        DropdownMenu(open, { open = false }, shape = RoundedCornerShape(12.dp), containerColor = Tok.raise) {
            options.forEach { (v, hint) ->
                DropdownMenuItem(
                    text = { Row { T(v, Modifier.weight(1f)); T(hint, Modifier.padding(start = 16.dp), 12.sp, Tok.fg2) } },
                    onClick = { onPick(v); open = false },
                    modifier = Modifier.background(if (v == value) Tok.active else Color.Transparent),
                )
            }
        }
    }
}

@Composable
private fun NewThread(started: (Thread) -> Unit) {
    var cli by remember { mutableStateOf(Cli.Claude) }
    var model by remember { mutableStateOf(Cli.Claude.models.first()) }
    var machine by remember { mutableStateOf(Sample.machines.first().name) }
    Box(Modifier.fillMaxSize().padding(12.dp, 24.dp, 12.dp, 80.dp), Alignment.Center) {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Segmented(Cli.entries.map { it.label }, cli.ordinal) { cli = Cli.entries[it]; model = cli.models.first() }
            Composer("What should the agent do?", cli, model, { model = it }, machine, { machine = it }, 88.dp) {
                started(Sample.start(it, cli, model, machine))
            }
        }
    }
}

@Composable
private fun Preview(url: String?) {
    if (url == null) {
        Box(Modifier.fillMaxSize().padding(32.dp), Alignment.Center) {
            T("Nothing to preview yet. It opens here once the agent starts a dev server.", color = Tok.fg2)
        }
        return
    }
    AndroidView(
        { WebView(it).apply { settings.javaScriptEnabled = true; webViewClient = WebViewClient() } },
        Modifier.fillMaxSize(),
        update = { if (it.url != url) it.loadUrl(url) },
    )
}

