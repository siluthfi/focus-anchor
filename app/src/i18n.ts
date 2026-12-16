// Strings come from the Rust core (one EN/ID table for the app, CLI and Markdown export).

let table: Record<string, string> = {};
export let lang = "en";

export function setStrings(strings: Record<string, string>, language: string) {
  table = strings;
  lang = language;
  document.documentElement.lang = language;
}

export function t(key: string, args: Record<string, string | number> = {}): string {
  let text = table[key] ?? key;
  for (const [name, value] of Object.entries(args)) text = text.split(`{${name}}`).join(String(value));
  return text;
}
