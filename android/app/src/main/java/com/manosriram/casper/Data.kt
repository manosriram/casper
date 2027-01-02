package com.manosriram.casper

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

// ponytail: sample data from designs/android-parked.html. Swap for the desktop app's threads once
// the phone has a way to reach it (nothing on the Mac listens for it yet).

enum class Cli(val label: String, val models: List<String>) {
    Claude("Claude Code", listOf("Sonnet", "Opus", "Haiku")),
    OpenCode("OpenCode", listOf("GLM", "DeepSeek")),
    Antigravity("Antigravity", listOf("Gemini Pro", "Gemini Flash")),
}

enum class Status { Wait, Live, Idle }

sealed interface Block
data class User(val text: String) : Block
data class Say(val text: String, val streaming: Boolean = false) : Block
data class Tool(
    val icon: String, val verb: String, val what: String, val meta: String = "",
    val out: String = "", val diff: List<Triple<String, Char, String>> = emptyList(),
) : Block
data class Perm(val cmd: String, val why: String = "") : Block

class Thread(
    val cli: Cli, val title: String, machine: String, status: Status, blocks: List<Block>, val preview: String? = null,
) {
    var machine by mutableStateOf(machine)
    var model by mutableStateOf(cli.models.first())
    var status by mutableStateOf(status)
    /** The answer to this thread's permission request, once given. */
    var approved by mutableStateOf<Boolean?>(null)
    val blocks = mutableStateListOf<Block>().apply { addAll(blocks) }

    fun answer(ok: Boolean) {
        if (status != Status.Wait) return
        approved = ok
        status = Status.Live
    }
}

class Machine(val name: String, val online: Boolean, val agents: Int, val latency: String = "")

private fun simple(cli: Cli, title: String, machine: String, status: Status, ask: String, say: String, cmd: String? = null) =
    Thread(cli, title, machine, status, listOfNotNull(User(ask), Say(say, status == Status.Live), cmd?.let { Perm(it) }))

object Sample {
    val machines = listOf(
        Machine("mac-studio", true, 4, "12 ms"),
        Machine("linux-dev", true, 5, "18 ms"),
        Machine("thinkpad", false, 0),
    )

    val threads = mutableStateListOf(
        Thread(
            Cli.Claude, "Session race", "mac-studio", Status.Wait, listOf(
                User("People get signed out at random on the login page. Find out why and fix it."),
                Say("The login page and the middleware both refresh an expired session. Whichever finishes second signs the person out. I moved both to one shared refresh."),
                Tool(
                    "edit", "Edited", "auth.ts", "+4 −2", diff = listOf(
                        Triple("24", '-', "const session = await getSession(req)"),
                        Triple("25", '-', "if (isExpired(session)) refresh(session)"),
                        Triple("24", '+', "let session = await getSession(req)"),
                        Triple("25", '+', "if (isExpired(session)) {"),
                        Triple("26", '+', "  session = await refreshOnce(session.id)"),
                        Triple("27", '+', "}"),
                        Triple("28", ' ', "return next(req, session)"),
                    ),
                ),
                Tool("spin", "Running", "bun test session", "12 of 31", out = "12 of 31 passed so far"),
                Perm("bun run db:migrate", "Adds a refresh_lock column to sessions."),
            ),
            preview = "http://mac-studio:5173/login",
        ),
        simple(Cli.OpenCode, "Postgres 18", "linux-dev", Status.Wait, "Upgrade the dev database to Postgres 18.", "The dump is saved and verified. Next step replaces the running container.", "docker compose up -d --force-recreate db"),
        simple(Cli.Claude, "Rate limiter", "linux-dev", Status.Live, "Add per-key rate limiting to the public API.", "Using a sliding window in Redis so bursts at the minute boundary do not slip through. I am adding the limit headers to every response now"),
        simple(Cli.Antigravity, "Onboarding", "mac-studio", Status.Live, "Tighten the onboarding copy.", "Step two repeats what step one already said, so I am folding them together"),
        simple(Cli.OpenCode, "Flaky CI tests", "linux-dev", Status.Live, "Find out why CI fails about one run in ten.", "Two tests share a temp directory. Running them in isolation 50 times to confirm"),
        simple(Cli.Claude, "Invoice PDF", "mac-studio", Status.Live, "Add PDF export to invoices.", "The layout matches the web view. Long tables still need a repeated header row"),
        simple(Cli.Claude, "Webhook retry", "linux-dev", Status.Idle, "Retry failed webhooks.", "Failed webhooks now retry five times over an hour, then stop and log the last error."),
        simple(Cli.Claude, "Trim bundle", "mac-studio", Status.Idle, "Cut the bundle size.", "The main bundle went from 412 KB to 268 KB. Most of it was an unused locale pack."),
        simple(Cli.OpenCode, "Cron cleanup", "linux-dev", Status.Idle, "Remove dead cron jobs.", "Removed three jobs that had not run since March."),
        simple(Cli.Antigravity, "Empty states", "mac-studio", Status.Idle, "Design the empty states.", "Projects, search and inbox each have an empty state with one action."),
        simple(Cli.Claude, "Typed client", "mac-studio", Status.Idle, "Generate types for the API client.", "The client is typed from the OpenAPI file and the build passes."),
        simple(Cli.OpenCode, "Log rotation", "linux-dev", Status.Idle, "Set up log rotation.", "Logs rotate daily and keep 14 days."),
    )

    fun start(text: String, cli: Cli, model: String, machine: String): Thread {
        val title = text.replace(Regex("@[\\w-]+\\s*"), "").take(28).ifBlank { "New thread" }
        return Thread(cli, title, machine, Status.Live, listOf(User(text), Say("Reading the project first", true)))
            .also { it.model = model; threads.add(0, it) }
    }
}
