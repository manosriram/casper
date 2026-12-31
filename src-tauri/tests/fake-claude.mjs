#!/usr/bin/env node
// Speaks Claude Code's stream-json protocol. What it does depends on the message it gets.
import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";

const args = process.argv.slice(2);
const flag = (n) => args[args.indexOf(n) + 1];
const resumed = args.includes("--resume") ? flag("--resume") : null;
const session = resumed ?? "session-1";
appendFileSync("starts.log", JSON.stringify({ resumed, model: flag("--model") }) + "\n");
if (process.env.CLAUDECODE) throw new Error("nested session");
if (resumed === "lost") {
  console.error("No conversation found with session ID: lost");
  process.exit(1);
}

const out = (m) => process.stdout.write(JSON.stringify({ parent_tool_use_id: null, ...m }) + "\n");
const event = (e) => out({ type: "stream_event", event: e });
const say = (t) => {
  event({ type: "content_block_start", content_block: { type: "text", text: "" } });
  for (const w of t.split(/(?<= )/)) event({ type: "content_block_delta", delta: { type: "text_delta", text: w } });
  event({ type: "content_block_stop" });
};
const use = (id, name, input) => out({ type: "assistant", message: { content: [{ type: "tool_use", id, name, input }] } });
const result = (id, content, extra = {}, is_error = false) =>
  out({ type: "user", message: { content: [{ type: "tool_result", tool_use_id: id, content, is_error }] }, tool_use_result: extra });
const done = (m = {}) => out({ type: "result", subtype: "success", is_error: false, ...m });

let waiting; // the permission request's callback

createInterface({ input: process.stdin }).on("line", (line) => {
  const m = JSON.parse(line);
  if (m.type === "control_response") return waiting?.(m.response.response);
  if (m.type === "control_request") {
    out({ type: "control_response", response: { subtype: "success", request_id: m.request_id, response: {} } });
    if (m.request.subtype === "interrupt" && !globalThis.stubborn) done({ subtype: "error_during_execution", is_error: true });
    return;
  }
  const text = m.message.content[0].text;
  out({ type: "system", subtype: "init", session_id: session });
  if (text === "edit") {
    const input = { file_path: "a.txt", old_string: "hello", new_string: "goodbye" };
    use("t1", "Edit", input);
    out({ type: "control_request", request_id: "r1", request: { subtype: "can_use_tool", tool_name: "Edit", tool_use_id: "t1", input } });
    waiting = (r) => {
      if (r.behavior === "allow") {
        writeFileSync("a.txt", readFileSync("a.txt", "utf8").replace(r.updatedInput.old_string, r.updatedInput.new_string));
        result("t1", "updated", { structuredPatch: [{ oldStart: 1, newStart: 1, lines: ["-hello", "+goodbye"] }] });
      } else result("t1", r.message, {}, true);
      say("All done.");
      done();
    };
  } else if (text === "hang") {
    use("t2", "Bash", { command: "sleep 100" });
    event({ type: "content_block_start", content_block: { type: "text", text: "" } });
    event({ type: "content_block_delta", delta: { type: "text_delta", text: "partial" } });
  } else if (text === "crash") {
    console.error("out of memory");
    process.exit(1);
  } else if (text === "fail") {
    done({ is_error: true, result: "Not logged in · Please run /login" });
  } else {
    out({ type: "assistant", parent_tool_use_id: "sub", message: { content: [{ type: "tool_use", id: "s1", name: "Read", input: {} }] } });
    say(`You said ${text}`);
    done();
  }
});
