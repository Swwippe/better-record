// Writes the table of features into the README, between its two markers.
import { readFileSync, writeFileSync } from "node:fs";
import { groups } from "./features.mjs";

const path = new URL("../README.md", import.meta.url);
const lower = (text) => (/^(On|With|By|In|After)\b/.test(text) ? text[0].toLowerCase() + text.slice(1) : text);
const cell = ([state, why]) =>
  ({ yes: why ?? "Yes", but: `Yes, ${lower(why ?? "")}`, trying: `_${why}_`, no: `**No**, ${lower(why ?? "")}` })[state];
const table = groups
  .map(
    (g) =>
      `**${g.title[0]}**\n\n| | Windows | Linux | macOS |\n|---|---|---|---|\n${g.rows.map(([en, , ...on]) => `| ${en} | ${on.map(cell).join(" | ")} |`).join("\n")}`,
  )
  .join("\n\n");
const [start, end] = ["<!-- features -->", "<!-- /features -->"];
const text = readFileSync(path, "utf8");
if (!text.includes(start) || !text.includes(end)) throw new Error("the README has no place for the table");
writeFileSync(path, `${text.slice(0, text.indexOf(start) + start.length)}\n\n${table}\n\n${text.slice(text.indexOf(end))}`);
