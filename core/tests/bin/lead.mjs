// What a fake CLI answers when casper lets it give jobs to others, or brings the results. Undefined for other messages.
let left = []; // who's asked after the ones before

export function lead(text) {
  if (!text.startsWith("<casper>")) return;
  const [rules, message] = [text.slice(0, text.indexOf("</casper>")), text.slice(text.indexOf("</casper>") + 11)];
  const names = [...rules.matchAll(/^- (\S+): /gm)].map((m) => m[1]);
  const ask = (n) => `<ask to="${n}">job for ${n}</ask>`;
  if (rules.includes("yours to see through")) {
    if (message.startsWith("quietly")) return "I have no part here.";
    if (message.startsWith("wrongly")) return `Asking.\n${ask("nobody")}`;
    if (message.startsWith("split")) return `Asking.\n${[1, 2].map((n) => `<ask to="${names[0]}">Part ${n}\ndo it</ask>`).join("\n")}`;
    left = message.startsWith("in order") ? names.splice(1) : [];
    return `Asking.\n${names.map(ask).join("\n")}`;
  }
  if (message.startsWith("then @") && !left.done) (left = [names[1]]).done = true;
  if (left.length) return `Next.\n${ask(left.shift())}`;
  return `Results: ${message}`;
}
