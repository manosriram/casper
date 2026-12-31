import { File, Globe, Pencil, Search, SquareTerminal, Workflow, Wrench } from "@lucide/vue";
import type { Hunk, ToolBody } from "./backend";

type Look = { icon: typeof Wrench; doing: string; done: string; what: string };

/** How a tool call reads in one line. Paths inside the thread's folder are shown without it. */
export function look({ name, input }: ToolBody, folder: string): Look {
  const path = String(input.file_path ?? input.notebook_path ?? input.path ?? "").replace(`${folder}/`, "");
  switch (name) {
    case "Bash":
      return { icon: SquareTerminal, doing: "Running", done: "Ran", what: String(input.command ?? "") };
    case "Read":
      return { icon: File, doing: "Reading", done: "Read", what: path };
    case "Edit":
    case "NotebookEdit":
      return { icon: Pencil, doing: "Editing", done: "Edited", what: path };
    case "Write":
      return { icon: Pencil, doing: "Writing", done: "Wrote", what: path };
    case "Grep":
    case "Glob":
      return { icon: Search, doing: "Searching", done: "Searched", what: String(input.pattern ?? "") };
    case "WebFetch":
    case "WebSearch":
      return { icon: Globe, doing: "Looking up", done: "Looked up", what: String(input.url ?? input.query ?? "") };
    case "Task":
    case "Agent":
      return { icon: Workflow, doing: "Sub-agent", done: "Sub-agent", what: String(input.description ?? "") };
    default: {
      const first = Object.values(input).find((v) => typeof v === "string") ?? "";
      const label = name.replace(/^mcp__/, "").replace(/__/g, ": ");
      return { icon: Wrench, doing: label, done: label, what: String(first) };
    }
  }
}

/** The change an edit asks to make, before there is a real diff. */
export function proposed({ name, input }: ToolBody): Hunk[] | null {
  const lines = (s: unknown, sign: string) => (s ? String(s).replace(/\n$/, "").split("\n").map((l) => sign + l) : []);
  if (name === "Edit" && "new_string" in input) return [{ lines: [...lines(input.old_string, "-"), ...lines(input.new_string, "+")] }];
  if (name === "Write" && "content" in input) return [{ lines: lines(input.content, "+") }];
  return null;
}
