package com.manosriram.casper

import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.rememberDrawerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

private val r8 = RoundedCornerShape(8.dp)

/** Chat, with the thread list in a drawer. No open thread means New Thread. */
@Composable
fun ChatScreen(openSettings: () -> Unit) {
    var preview by rememberSaveable { mutableStateOf(false) }
    val drawer = rememberDrawerState(DrawerValue.Closed)
    val scope = rememberCoroutineScope()
    fun close() = scope.launch { drawer.close() }
    BackHandler(drawer.isOpen) { close() }
    val t = Casper.thread
    // Once the list arrives, open the first thread that needs you, else the newest.
    var chosen by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(Casper.threads.isEmpty()) {
        val all = Casper.threads
        if (!chosen && Casper.current == null && all.isNotEmpty()) {
            chosen = true
            Casper.open((all.firstOrNull { it.status == "permission" } ?: all.first()).id)
        }
    }

    ModalNavigationDrawer(
        drawerState = drawer,
        drawerContent = {
            ModalDrawerSheet(Modifier.width(304.dp), RectangleShape, drawerContainerColor = Tok.side) {
                ThreadList(
                    onPick = { Casper.open(it); preview = false; close() },
                    onNew = { chosen = true; Casper.open(null); preview = false; close() },
                    onSettings = { close(); openSettings() },
                )
            }
        },
    ) {
        Column(Modifier.fillMaxSize().background(Tok.bg)) {
            AppBar(t, preview, { preview = it }) { scope.launch { drawer.open() } }
            Problem()
            when {
                t == null -> NewThread()
                preview -> Preview(t)
                else -> {
                    Stream(t, Modifier.weight(1f))
                    Box(Modifier.padding(12.dp, 8.dp, 12.dp, 4.dp)) { Reply(t) }
                }
            }
        }
    }
}

/** What went wrong last, for a few seconds. */
@Composable
private fun Problem() {
    val said = Casper.problem ?: return
    LaunchedEffect(said) { delay(5000); if (Casper.problem == said) Casper.problem = null }
    T(said, Modifier.fillMaxWidth().background(Tok.del).clickable { Casper.problem = null }.padding(16.dp, 8.dp), 13.sp, Tok.fg)
}

@Composable
private fun AppBar(t: ThreadInfo?, preview: Boolean, setPreview: (Boolean) -> Unit, openDrawer: () -> Unit) {
    Row(Modifier.height(56.dp).padding(start = 4.dp, end = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Tap(I.menu, "Threads", onClick = openDrawer)
        Column(Modifier.weight(1f).padding(start = 4.dp)) {
            T(t?.title ?: "New thread", weight = Medium, lines = 1)
            if (t != null) Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                StatusDot(if (t.away || !Casper.connected) Dot.Off else Dot.On)
                T("@${t.machineName}" + if (t.away) ", can't be reached" else "", size = 12.sp, color = Tok.fg2, lines = 1)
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
private fun ThreadList(onPick: (Long) -> Unit, onNew: () -> Unit, onSettings: () -> Unit) {
    Column(Modifier.fillMaxSize().padding(8.dp, 24.dp)) {
        Item(I.plus, "New Thread", Casper.current == null, onNew)
        val groups = listOf("permission" to "Needs you", "working" to "Working", "idle" to "Recent")
            .map { (s, l) -> Triple(s, l, Casper.threads.filter { it.status == s }) }.filter { it.third.isNotEmpty() }
        LazyColumn(Modifier.weight(1f).padding(vertical = 4.dp)) {
            if (Casper.threads.isEmpty()) item {
                T(if (Casper.connected) "No threads yet." else "Connecting to casper…", Modifier.padding(8.dp, 12.dp), 13.sp, Tok.fg3)
            }
            groups.forEach { (s, label, rows) ->
                item(key = s) {
                    T(if (s == "idle") label else "$label ${rows.size}", Modifier.padding(8.dp, 12.dp, 8.dp, 4.dp), 12.sp, Tok.fg3)
                }
                items(rows, key = { it.id }) { ThreadRow(it, it.id == Casper.current) { onPick(it.id) } }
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
private fun ThreadRow(t: ThreadInfo, on: Boolean, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().height(52.dp).clip(r8).background(if (on) Tok.active else Color.Transparent)
            .clickable(onClick = onClick).padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        CliIcon(t.provider)
        Column(Modifier.weight(1f)) {
            T(t.title, color = if (on || t.status != "idle") Tok.fg else Tok.fg2, lines = 1)
            T("@${t.machineName}", size = 12.sp, color = if (on) Tok.fg2 else Tok.fg3, lines = 1)
        }
        StatusFor(t)
    }
}

// ---------- Stream ----------

@Composable
private fun Stream(t: ThreadInfo, modifier: Modifier) {
    val all = Casper.items.toList()
    val rows = all.filter { shown(it, all) }
    if (rows.isEmpty()) {
        Box(modifier.fillMaxWidth(), Alignment.Center) { T(if (Casper.connected) "" else "Connecting to casper…", color = Tok.fg3) }
        return
    }
    // Reversed, so it opens at the newest message and stays there as messages arrive.
    LazyColumn(
        modifier.fillMaxWidth(), reverseLayout = true, contentPadding = PaddingValues(16.dp, 12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.Bottom),
    ) {
        items(rows.asReversed(), key = { it.id }) { ItemView(it, t, all) { id -> Casper.open(id) } }
    }
}

@Composable
fun Button(label: String, modifier: Modifier = Modifier, primary: Boolean = false, enabled: Boolean = true, onClick: () -> Unit) {
    Box(
        modifier.height(48.dp).clip(r8)
            .then(if (primary) Modifier.background(Tok.pri) else Modifier.border(1.dp, Tok.ctl, r8))
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick).padding(horizontal = 16.dp),
        Alignment.Center,
    ) { T(label, size = 15.sp, color = (if (primary) Tok.priFg else Tok.fg).copy(alpha = if (enabled) 1f else .5f)) }
}

// ---------- Composer ----------

@Composable
private fun Reply(t: ThreadInfo) {
    var text by rememberSaveable(t.id) { mutableStateOf("") }
    Composer(
        "Reply", t.status == "working", text, { text = it },
        foot = { CliIcon(t.provider); T(Casper.modelName(t.provider, t.model), size = 13.sp, color = Tok.fg2, lines = 1) },
        stop = { Casper.stop(t.id) },
    ) { Casper.send(t.id, it) }
}

/** The box messages are written in. `foot` goes left of the send button, which is a stop button while `busy`. */
@Composable
private fun Composer(
    hint: String, busy: Boolean, text: String, setText: (String) -> Unit, foot: @Composable () -> Unit,
    minHeight: Dp = 44.dp, stop: () -> Unit = {}, send: (String) -> Unit,
) {
    var focused by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(16.dp)
    fun submit() { text.trim().takeIf { it.isNotEmpty() }?.let { send(it); setText("") } }
    Column(Modifier.fillMaxWidth().clip(shape).background(Tok.raise).border(1.dp, if (focused) Tok.fg3 else Tok.ctl, shape)) {
        BasicTextField(
            text, setText,
            Modifier.fillMaxWidth().heightIn(minHeight, 200.dp).padding(16.dp, 12.dp, 16.dp, 4.dp)
                .onFocusChanged { focused = it.isFocused }.semantics { contentDescription = "Message" },
            textStyle = TextStyle(Tok.fg, 16.sp, lineHeight = 24.sp),
            cursorBrush = SolidColor(Tok.live),
            decorationBox = { inner -> Box { if (text.isEmpty()) T(hint, size = 16.sp, color = Tok.fg3); inner() } },
        )
        Row(Modifier.padding(start = 8.dp, end = 4.dp, bottom = 4.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            foot()
            Spacer(Modifier.weight(1f))
            val label = if (busy) "Stop" else "Send"
            Box(
                Modifier.size(48.dp).clip(r8).clickable(role = Role.Button) { if (busy) stop() else submit() }
                    .semantics { contentDescription = label },
                Alignment.Center,
            ) {
                Box(Modifier.size(36.dp).clip(RoundedCornerShape(10.dp)).background(Tok.pri), Alignment.Center) {
                    Ico(if (busy) I.stop else I.up, Tok.priFg)
                }
            }
        }
    }
}

/** A quiet 48dp picker, like the mockup's `.pick`. Options are (value, label, hint). */
@Composable
private fun <V> Pick(icon: @Composable () -> Unit, label: String, name: String, options: List<Triple<V, String, String>>, onPick: (V) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        Row(
            Modifier.height(48.dp).clip(r8).clickable(role = Role.DropdownList) { open = true }.padding(horizontal = 4.dp)
                .semantics { contentDescription = "$name: $label" },
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            icon()
            T(label, size = 13.sp, color = Tok.fg2, lines = 1)
            Ico(I.chev, Tok.fg2, 12.dp)
        }
        DropdownMenu(open, { open = false }, shape = RoundedCornerShape(12.dp), containerColor = Tok.raise) {
            options.forEach { (v, l, hint) ->
                DropdownMenuItem(
                    text = { Row { T(l, Modifier.weight(1f), lines = 1); if (hint.isNotEmpty()) T(hint, Modifier.padding(start = 16.dp), 12.sp, Tok.fg2) } },
                    onClick = { onPick(v); open = false },
                    modifier = Modifier.background(if (l == label) Tok.active else Color.Transparent),
                )
            }
        }
    }
}

@Composable
private fun NewThread() {
    val machines = Casper.machines
    val clis = Casper.clis
    var machine by rememberSaveable { mutableStateOf<Long?>(null) }
    var cli by rememberSaveable { mutableStateOf<String?>(null) }
    var model by rememberSaveable { mutableStateOf<String?>(null) }
    var folder by rememberSaveable { mutableStateOf<String?>(null) }
    var text by rememberSaveable { mutableStateOf("") }
    val m = machines.firstOrNull { it.id == machine } ?: machines.firstOrNull { it.local } ?: machines.firstOrNull()
    val c = clis.firstOrNull { it.id == cli } ?: clis.firstOrNull()
    val mod = c?.models?.firstOrNull { it.id == model } ?: c?.models?.firstOrNull()
    // ponytail: folders are the ones this machine's threads use. Let people type one if they start elsewhere.
    val folders = Casper.threads.filter { it.machine == m?.id }.map { it.folder }.distinct().ifEmpty { listOf("~") }
    val f = folder?.takeIf { it in folders } ?: folders.first()
    if (m == null || c == null || mod == null) {
        Box(Modifier.fillMaxSize().padding(24.dp), Alignment.Center) {
            T(if (Casper.connected) "casper has no CLI it can use on this Mac." else "Connecting to casper…", color = Tok.fg2)
        }
        return
    }
    // Centred a little above the middle, as on the desktop. The spacers give way to the keyboard.
    Column(Modifier.fillMaxSize().padding(12.dp, 16.dp)) {
        Spacer(Modifier.weight(1f))
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            // `@name` at the end picks a machine, as on the desktop. The picker then shows it, so the word goes.
            val mention = Regex("(^|\\s)@([\\w-]*)$").find(text)
            val hits = mention?.let { w -> machines.filter { it.name.startsWith(w.groupValues[2], ignoreCase = true) } }.orEmpty()
            hits.forEach { hit ->
                Row(
                    Modifier.fillMaxWidth().height(48.dp).clip(r8).background(Tok.raise).clickable {
                        machine = hit.id
                        text = text.substring(0, mention!!.range.first + mention.groupValues[1].length)
                    }.padding(horizontal = 12.dp),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Ico(I.node, Tok.fg2, 14.dp)
                    T("@${hit.name}", Modifier.weight(1f), lines = 1)
                    if (hit.local) T("This Mac", size = 12.sp, color = Tok.fg2)
                }
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Pick({ Ico(I.node, Tok.fg2, 14.dp) }, "@${m.name}", "Machine", machines.map { Triple(it.id, "@${it.name}", "") }) { machine = it }
                Pick({ Ico(I.folder, Tok.fg2, 14.dp) }, f.trimEnd('/').substringAfterLast('/').ifEmpty { f }, "Folder", folders.map { Triple(it, it, "") }) { folder = it }
            }
            Composer(
                "What should the agent do? Type @ for a machine.", false, text, { text = it },
                foot = {
                    val all = clis.flatMap { x -> x.models.map { Triple(x.id to it.id, it.name, x.name) } }
                    Pick({ CliIcon(c.id) }, mod.name, "Model", all) { (x, y) -> cli = x; model = y }
                },
                minHeight = 88.dp,
            ) { Casper.create(it, c.id, mod.id, m.id, f) }
        }
        Spacer(Modifier.weight(1.4f))
    }
}

/** The thread's dev server, through casper. */
@Composable
private fun Preview(t: ThreadInfo) {
    var port by rememberSaveable(t.id) { mutableStateOf<Int?>(null) }
    var tries by remember(t.id) { mutableStateOf(0) }
    var opened by remember(t.id) { mutableStateOf<Result<Pair<String, String>>?>(null) }
    var failed by remember(t.id) { mutableStateOf<String?>(null) }
    LaunchedEffect(t.id, port, tries) {
        opened = null
        failed = null
        opened = Casper.preview(t.id, port)
    }
    val retry: () -> Unit = { tries++ }
    val result = opened
    when {
        result == null -> Box(Modifier.fillMaxSize(), Alignment.Center) { T("Opening the preview…", color = Tok.fg2) }
        result.isFailure -> Unreachable(result.exceptionOrNull()?.message ?: "Couldn't open the preview.", retry) { port = it }
        else -> Column(Modifier.fillMaxSize()) {
            val (url, display) = result.getOrThrow()
            var web by remember { mutableStateOf<WebView?>(null) }
            Row(Modifier.fillMaxWidth().height(40.dp).padding(start = 16.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                StatusDot(if (failed == null) Dot.On else Dot.Off)
                T(display, Modifier.weight(1f), 12.sp, Tok.fg2, mono = true, lines = 1)
                Tap(I.reload, "Reload") { failed = null; web?.reload() }
            }
            failed?.let { Unreachable(it, { failed = null; web?.reload() }) { p -> port = p } } ?: AndroidView(
                { context ->
                    WebView(context).apply {
                        settings.javaScriptEnabled = true
                        settings.domStorageEnabled = true
                        webViewClient = object : WebViewClient() {
                            override fun onReceivedError(view: WebView, req: WebResourceRequest, error: WebResourceError) {
                                if (req.isForMainFrame) failed = "Couldn't load $display: ${error.description}."
                            }
                            override fun onReceivedHttpError(view: WebView, req: WebResourceRequest, res: WebResourceResponse) {
                                if (req.isForMainFrame && res.statusCode >= 500) failed = "$display answered ${res.statusCode}. Is the dev server still running?"
                            }
                        }
                        loadUrl(url)
                        web = this
                    }
                },
                Modifier.fillMaxSize(),
            )
        }
    }
}

/** Why the preview can't show, with a way to try again or pick another port. */
@Composable
private fun Unreachable(said: String, retry: () -> Unit, open: (Int) -> Unit) {
    var typed by rememberSaveable { mutableStateOf("") }
    Column(Modifier.fillMaxSize().padding(24.dp), verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically)) {
        T("Nothing to show", size = 16.sp, weight = Medium)
        T(said, color = Tok.fg2)
        Button("Try Again", Modifier.fillMaxWidth(), primary = true, onClick = retry)
        Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Box(Modifier.weight(1f)) {
                Field("Or open a port", typed, "5173", KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Go)) { typed = it.filter(Char::isDigit).take(5) }
            }
            Button("Open", enabled = typed.isNotEmpty()) { typed.toIntOrNull()?.let(open) }
        }
    }
}
