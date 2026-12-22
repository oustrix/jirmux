import hljs from "highlight.js/lib/core";
import bash from "highlight.js/lib/languages/bash";
import css from "highlight.js/lib/languages/css";
import dockerfile from "highlight.js/lib/languages/dockerfile";
import go from "highlight.js/lib/languages/go";
import ini from "highlight.js/lib/languages/ini";
import javascript from "highlight.js/lib/languages/javascript";
import json from "highlight.js/lib/languages/json";
import makefile from "highlight.js/lib/languages/makefile";
import markdown from "highlight.js/lib/languages/markdown";
import protobuf from "highlight.js/lib/languages/protobuf";
import python from "highlight.js/lib/languages/python";
import rust from "highlight.js/lib/languages/rust";
import sql from "highlight.js/lib/languages/sql";
import typescript from "highlight.js/lib/languages/typescript";
import xml from "highlight.js/lib/languages/xml";
import yaml from "highlight.js/lib/languages/yaml";
import { isGap, type Line, type Row, type Span, splitPath } from "./diffRows";

const LANGUAGES = {
  bash,
  css,
  dockerfile,
  go,
  ini,
  javascript,
  json,
  makefile,
  markdown,
  protobuf,
  python,
  rust,
  sql,
  typescript,
  xml,
  yaml,
};
for (const [name, language] of Object.entries(LANGUAGES))
  hljs.registerLanguage(name, language);

type Language = keyof typeof LANGUAGES;
const BY_EXTENSION: Record<string, Language> = {
  sh: "bash",
  zsh: "bash",
  bash: "bash",
  css: "css",
  dockerfile: "dockerfile",
  go: "go",
  ini: "ini",
  toml: "ini",
  js: "javascript",
  jsx: "javascript",
  mjs: "javascript",
  json: "json",
  jsonl: "json",
  mk: "makefile",
  md: "markdown",
  proto: "protobuf",
  py: "python",
  rs: "rust",
  sql: "sql",
  ts: "typescript",
  tsx: "typescript",
  html: "xml",
  xml: "xml",
  svg: "xml",
  yaml: "yaml",
  yml: "yaml",
};

export function languageOf(path: string): Language | null {
  const name = splitPath(path)[1].toLowerCase();
  if (name.startsWith("dockerfile")) return "dockerfile";
  if (name === "makefile") return "makefile";
  const ext = name.slice(name.lastIndexOf(".") + 1);
  return Object.hasOwn(BY_EXTENSION, ext) ? BY_EXTENSION[ext] : null;
}

/** A piece of a line; `cls` is empty for plain text. */
export interface Token {
  cls: string;
  text: string;
}

/** Longer texts are shown plain: colouring them would freeze the window. */
const MAX_LENGTH = 400_000;

const ENTITIES: Record<string, string> = {
  "&amp;": "&",
  "&lt;": "<",
  "&gt;": ">",
  "&quot;": '"',
  "&#x27;": "'",
};

/** Colours `text` as a whole and cuts it into lines. */
export function tokenLines(text: string, language: Language): Token[][] {
  const html = hljs.highlight(text, { language, ignoreIllegals: true }).value;
  const lines: Token[][] = [[]];
  const open: string[] = [];
  for (const [part] of html.matchAll(/<[^>]*>|[^<]+/g)) {
    if (part === "</span>") open.pop();
    else if (part[0] === "<") open.push(/"([^"]*)"/.exec(part)?.[1] ?? "");
    else {
      const plain = part.replace(/&[^;]+;/g, (e) => ENTITIES[e] ?? e);
      plain.split("\n").forEach((piece, i) => {
        if (i > 0) lines.push([]);
        if (piece) lines.at(-1)?.push({ cls: open.at(-1) ?? "", text: piece });
      });
    }
  }
  return lines;
}

/**
 * The colours of a diff's lines. Each side is coloured as one text, so that a
 * comment or a string over several lines is seen whole.
 */
export function colourLines(lines: Line[], path: string): Map<Row, Token[]> {
  const out = new Map<Row, Token[]>();
  const language = languageOf(path);
  if (!language) return out;
  const colour = (rows: Row[]) => {
    const text = rows.map((r) => r.text).join("\n");
    if (!text || text.length > MAX_LENGTH) return;
    const tokens = tokenLines(text, language);
    rows.forEach((r, i) => void out.set(r, tokens[i]));
  };
  let part: Row[] = [];
  const flush = () => {
    // Unchanged lines are in both: the new side has the last word.
    if (part.some((r) => r.kind === "del"))
      colour(part.filter((r) => r.kind === "same" || r.kind === "del"));
    colour(part.filter((r) => r.kind === "same" || r.kind === "add"));
    part = [];
  };
  for (const l of lines) {
    if (isGap(l)) flush();
    else part.push(l);
  }
  flush();
  return out;
}

/** Cuts tokens at the ends of `spans`; what is inside one is `marked`. */
export function markTokens(
  tokens: Token[],
  spans: Span[],
): (Token & { marked: boolean })[] {
  const out: (Token & { marked: boolean })[] = [];
  let at = 0;
  for (const { cls, text } of tokens) {
    const end = at + text.length;
    const push = (to: number, marked: boolean) => {
      if (to > at)
        out.push({
          cls,
          text: text.slice(at - end + text.length, to - end + text.length),
          marked,
        });
      at = Math.max(at, to);
    };
    for (const [from, to] of spans) {
      push(Math.min(from, end), false);
      push(Math.min(to, end), true);
    }
    push(end, false);
  }
  return out;
}
