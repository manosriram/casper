package com.manosriram.casper

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.json.JSONArray
import org.json.JSONObject

private val r8 = RoundedCornerShape(8.dp)

/** A tool call in one line, as the desktop app's `tools.rs` has it. Paths inside the thread's folder are shown without it. */
class Look(val icon: ImageVector, val doing: String, val done: String, val what: String)

fun look(b: JSONObject, folder: String): Look {
    val input = b.optJSONObject("input") ?: JSONObject()
    fun text(k: String) = input.optString(k)
    val path = listOf("file_path", "notebook_path", "path").map(::text).firstOrNull { it.isNotEmpty() }.orEmpty()
    val short = path.removePrefix("$folder/")
    return when (val name = b.optString("name")) {
        "Bash" -> Look(I.terminal, "Running", "Ran", text("command"))
        "Read" -> Look(I.file, "Reading", "Read", short)
        "Edit", "NotebookEdit" -> Look(I.edit, "Editing", "Edited", short)
        "Write" -> Look(I.edit, "Writing", "Wrote", short)
        "Grep", "Glob" -> Look(I.search, "Searching", "Searched", text("pattern"))
        "WebFetch", "WebSearch" -> Look(I.globe, "Looking up", "Looked up", text("url").ifEmpty { text("query") })
        "Task", "Agent" -> Look(I.run, "Sub-agent", "Sub-agent", text("description"))
        else -> {
            val label = name.removePrefix("mcp__").replace("__", ": ")
            val first = input.keys().asSequence().map { input.opt(it) }.filterIsInstance<String>().firstOrNull().orEmpty()
            Look(I.wrench, label, label, first)
        }
    }
}

/** One line of a diff: its number in the file, `+`, `-` or a space, and the text. */
data class DiffLine(val n: Int?, val sign: Char, val text: String)

/** The change a tool made, or an edit asks to make before there is a real diff. */
fun diff(b: JSONObject): List<DiffLine>? {
    b.optJSONArray("patch")?.let { hunks -> return lines(hunks) }
    val input = b.optJSONObject("input") ?: return null
    fun signed(key: String, sign: Char) = input.optString(key).lines().filter { it.isNotEmpty() }.map { DiffLine(null, sign, it) }
    return when (b.optString("name")) {
        "Edit" -> if (input.has("new_string")) signed("old_string", '-') + signed("new_string", '+') else null
        "Write" -> if (input.has("content")) signed("content", '+') else null
        else -> null
    }
}

private fun lines(hunks: JSONArray): List<DiffLine> = (0 until hunks.length()).flatMap { h ->
    val hunk = hunks.getJSONObject(h)
    var (old, new) = hunk.optInt("oldStart", 1) to hunk.optInt("newStart", 1)
    val all = hunk.optJSONArray("lines") ?: JSONArray()
    (0 until all.length()).map { i ->
        val line = all.getString(i)
        val sign = line.firstOrNull() ?: ' '
        when (sign) {
            '-' -> DiffLine(old++, '-', line.drop(1))
            '+' -> DiffLine(new++, '+', line.drop(1))
            else -> DiffLine(new++.also { old++ }, ' ', line.drop(1))
        }
    }
}

@Composable
fun ItemView(i: Item, t: ThreadInfo, all: List<Item>, open: (Long) -> Unit) {
    when (i.kind) {
        // At most 85% wide, hugging shorter messages.
        "user" -> Row(Modifier.fillMaxWidth(), Arrangement.End) {
            Box(Modifier.fillMaxWidth(.85f), Alignment.CenterEnd) {
                T(i.text, Modifier.clip(RoundedCornerShape(12.dp)).background(Tok.active).padding(12.dp, 8.dp), 15.sp)
            }
        }
        // ponytail: Markdown shows as written. Render it when replies with code blocks get hard to read.
        "text" -> T(i.text.trim() + if (i.open) " ▍" else "", size = 15.sp)
        "tool" -> ToolCard(i, t.folder)
        "permission" -> if (i.open) PermCard(i, t) else Answered(i, t.folder)
        "note" -> T(i.text, color = if (i.body.optBoolean("error")) Tok.bad else Tok.fg2)
        "handoff" -> Handoff(i, all, open)
    }
}

/** Whether an item is worth a row: a tool waiting for an answer shows only as its permission request. */
fun shown(i: Item, all: List<Item>) = when (i.kind) {
    "text" -> i.text.isNotBlank()
    "tool" -> {
        val id = i.body.opt("tool_id")
        all.none { it.kind == "permission" && it.open && it.body.opt("tool_id") == id }
    }
    else -> true
}

@Composable
private fun ToolCard(i: Item, folder: String) {
    var open by rememberSaveable(i.id) { mutableStateOf(false) }
    val turn by animateFloatAsState(if (open) 180f else 0f, label = "chev")
    val l = look(i.body, folder)
    val lines = diff(i.body)
    val failed = i.body.optBoolean("failed")
    Column(Modifier.fillMaxWidth().clip(r8).then(if (open) Modifier.border(1.dp, Tok.line, r8) else Modifier)) {
        Row(
            Modifier.fillMaxWidth().height(48.dp).clip(r8).clickable { open = !open }.padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Ico(if (i.open) I.spin else l.icon, Tok.fg2, 14.dp)
            T(if (i.open) l.doing else l.done, size = 13.sp, color = Tok.fg2, lines = 1)
            T(l.what, Modifier.weight(1f), 12.sp, Tok.fg, mono = true, lines = 1)
            when {
                failed -> T("Failed", size = 13.sp, color = Tok.bad)
                lines != null && !i.open -> {
                    T("+${lines.count { it.sign == '+' }}", size = 13.sp, color = Tok.ok)
                    T("−${lines.count { it.sign == '-' }}", size = 13.sp, color = Tok.bad)
                }
            }
            Ico(I.chev, Tok.fg2, 14.dp, Modifier.rotate(turn))
        }
        if (open) {
            val output = i.body.optString("output")
            when {
                lines != null -> Diff(lines)
                output.isNotEmpty() -> Output(output)
                else -> Output((i.body.optJSONObject("input") ?: JSONObject()).toString(2))
            }
        }
    }
}

@Composable
private fun Output(text: String) {
    // ponytail: long output is cut. Page through it if anyone needs all of it on a phone.
    val shown = if (text.length > 4000) text.take(4000) + "\n… (cut)" else text
    Box(Modifier.heightIn(max = 320.dp).verticalScroll(rememberScrollState())) {
        T(shown, Modifier.padding(30.dp, 4.dp, 12.dp, 12.dp), 12.sp, Tok.fg2, mono = true)
    }
}

@Composable
fun Diff(lines: List<DiffLine>) {
    Column(
        Modifier.fillMaxWidth().heightIn(max = 400.dp).verticalScroll(rememberScrollState()).background(Tok.bg)
            .horizontalScroll(rememberScrollState()).padding(vertical = 4.dp),
    ) {
        lines.take(400).forEach { (n, sign, code) ->
            val bg = when (sign) { '+' -> Tok.add; '-' -> Tok.del; else -> Color.Transparent }
            Row(Modifier.background(bg).height(20.dp), verticalAlignment = Alignment.CenterVertically) {
                T(n?.toString().orEmpty(), Modifier.width(40.dp).padding(end = 8.dp), 12.sp, Tok.fg3, mono = true)
                T(if (sign == '-') "−" else sign.toString(), Modifier.width(20.dp), 12.sp, if (sign == '+') Tok.ok else Tok.bad, mono = true)
                T(code, Modifier.padding(end = 12.dp), 12.sp, mono = true, lines = 1)
            }
        }
    }
}

@Composable
private fun PermCard(i: Item, t: ThreadInfo) {
    val b = i.body
    val name = b.optString("name")
    val l = look(b, t.folder)
    val input = b.optJSONObject("input") ?: JSONObject()
    val title = when (name) {
        "ExitPlanMode" -> "Go ahead with this plan?"
        "Bash" -> "Run this on @${t.machineName}?"
        "Edit", "Write", "Read" -> "$name ${l.what}?"
        else -> "Allow ${l.done}?"
    }
    val lines = diff(b)
    val shape = RoundedCornerShape(12.dp)
    Column(
        Modifier.fillMaxWidth().clip(shape).background(Tok.waitBg).border(1.dp, Tok.waitLine, shape).padding(16.dp)
            .semantics { contentDescription = "Permission request: $title" },
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Ico(I.hand, Tok.wait)
            T(title, size = 15.sp, weight = Medium)
        }
        val plan = input.optString("plan")
        when {
            name == "ExitPlanMode" && plan.isNotEmpty() ->
                T(plan, Modifier.fillMaxWidth().clip(RoundedCornerShape(6.dp)).background(Tok.bg).padding(12.dp, 8.dp))
            lines != null -> Box(Modifier.clip(RoundedCornerShape(6.dp))) { Diff(lines) }
            else -> {
                val exact = if (name == "Bash") input.optString("command") else input.toString(2)
                Box(Modifier.heightIn(max = 240.dp).verticalScroll(rememberScrollState())) {
                    T(exact, Modifier.fillMaxWidth().clip(RoundedCornerShape(6.dp)).background(Tok.bg).padding(8.dp, 4.dp), 12.5.sp, mono = true)
                }
            }
        }
        val why = b.optString("why")
        if (why.isNotEmpty() && lines == null) T(why, color = Tok.fg2)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button("Approve", Modifier.weight(1f), primary = true) { Casper.answer(t.id, i.id, true) }
            Button("Deny", Modifier.weight(1f)) { Casper.answer(t.id, i.id, false) }
        }
    }
}

@Composable
private fun Answered(i: Item, folder: String) {
    val (icon, said) = when {
        !i.body.has("allowed") -> I.x to "Not answered"
        i.body.optBoolean("allowed") -> I.check to "Approved"
        else -> I.x to "Denied"
    }
    val what = if (i.body.optString("name") == "ExitPlanMode") "plan" else look(i.body, folder).what
    Row(Modifier.height(32.dp).padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Ico(icon, Tok.fg2, 14.dp)
        T(said, size = 13.sp, color = Tok.fg2)
        T(what, size = 12.sp, color = Tok.fg2, mono = true, lines = 1)
    }
}

/** A job given to another model, in a linked thread. */
@Composable
private fun Handoff(i: Item, all: List<Item>, open: (Long) -> Unit) {
    val to = i.body.optLong("thread")
    val linked = Casper.threads.firstOrNull { it.id == to }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (!i.body.optBoolean("asked") && i.text.isNotBlank()) T(i.text, size = 15.sp)
        Row(
            Modifier.fillMaxWidth().clip(r8).border(1.dp, Tok.line, r8).clickable(enabled = linked != null) { open(to) }
                .padding(12.dp, 10.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (linked != null) CliIcon(linked.provider) else Ico(I.link, Tok.fg2, 14.dp)
            Column(Modifier.weight(1f)) {
                T(linked?.title ?: "Linked thread", lines = 1)
                if (linked != null) T("${Casper.modelName(linked.provider, linked.model)} · @${linked.machineName}", size = 12.sp, color = Tok.fg2, lines = 1)
            }
            linked?.let { StatusFor(it) }
        }
    }
}

/** The dot for a thread's status: needs permission, working, or none. */
@Composable
fun StatusFor(t: ThreadInfo) = when (t.status) {
    "permission" -> StatusDot(Dot.Wait, Modifier.semantics { contentDescription = "Needs permission" })
    "working" -> StatusDot(Dot.Live, Modifier.semantics { contentDescription = "Working" })
    else -> Unit
}
