// Writes the licences of everything the installed app contains (Rust crates
// of the build for this computer, or for `target`, and npm packages of the page) into one text file.
//
//   node tools/licenses/generate.mjs <output file> [target]

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const output = process.argv[2];
const target =
  process.argv[3] ?? /^host: (.+)$/m.exec(execFileSync("rustc", ["-vV"], { cwd: root, encoding: "utf8" }))?.[1];
if (!output) throw new Error("usage: generate.mjs <output file>");

const isLicence = (name) => /^(licen[cs]e|copying|notice|unlicense|copyright|ofl)/i.test(name);

function licencesIn(folder) {
  if (!existsSync(folder)) return [];
  return readdirSync(folder, { withFileTypes: true })
    .filter((e) => e.isFile() && isLicence(e.name))
    .map((e) => readFileSync(join(folder, e.name), "utf8").replaceAll("\r\n", "\n").trim());
}

/** Crates that are linked into the app: not build tools nor tests. */
function crates() {
  const metadata = JSON.parse(
    execFileSync(
      "cargo",
      ["metadata", "--format-version", "1", "--locked", "--filter-platform", target],
      { cwd: root, maxBuffer: 1 << 28, encoding: "utf8" },
    ),
  );
  const nodes = new Map(metadata.resolve.nodes.map((n) => [n.id, n]));
  const app = metadata.packages.find((p) => p.name === "br-desktop");
  const seen = new Set([app.id]);
  const queue = [app.id];
  while (queue.length > 0) {
    for (const dep of nodes.get(queue.pop()).deps) {
      if (seen.has(dep.pkg) || !dep.dep_kinds.some((k) => k.kind === null)) continue;
      seen.add(dep.pkg);
      queue.push(dep.pkg);
    }
  }
  return metadata.packages
    .filter((p) => seen.has(p.id) && p.source !== null)
    .map((p) => ({ name: p.name, version: p.version, licence: p.license ?? "see below", texts: licencesIn(dirname(p.manifest_path)) }));
}

/** The page's own dependencies, and theirs. */
function packages() {
  const found = new Map();
  const visit = (name, from) => {
    let folder = from;
    let path;
    while (!existsSync((path = join(folder, "node_modules", name, "package.json")))) {
      const up = dirname(folder);
      if (up === folder) return;
      folder = up;
    }
    const manifest = JSON.parse(readFileSync(path, "utf8"));
    const key = `${manifest.name} ${manifest.version}`;
    if (found.has(key)) return;
    // pnpm: the real folder has the package's own dependencies beside it.
    const real = execFileSync(process.execPath, ["-p", "require('fs').realpathSync(process.argv[1])", dirname(path)], { encoding: "utf8" }).trim();
    found.set(key, { name: manifest.name, version: manifest.version, licence: manifest.license, texts: licencesIn(real) });
    for (const dep of Object.keys(manifest.dependencies ?? {})) visit(dep, real);
  };
  const page = join(root, "apps", "desktop");
  const manifest = JSON.parse(readFileSync(join(page, "package.json"), "utf8"));
  for (const name of Object.keys(manifest.dependencies)) visit(name, page);
  return [...found.values()];
}

const all = [...crates(), ...packages()].sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
// The same text is written once, under everything that uses it.
const groups = new Map();
for (const p of all) {
  const text = p.texts.join("\n\n") || `Published under: ${p.licence} (the package has no licence file).`;
  groups.set(text, [...(groups.get(text) ?? []), `${p.name} ${p.version} (${p.licence})`]);
}
if (target.includes("linux")) {
  // Downloaded by the app: its licence asks to be shown with it.
  const text = readFileSync(join(root, "crates/br-codec/src/openh264/LICENSE-CISCO.txt"), "utf8").replaceAll("\r\n", "\n").trim();
  groups.set(text, ["OpenH264 Video Codec provided by Cisco Systems, Inc. (downloaded from Cisco)"]);
}
const line = "=".repeat(78);
const body = [...groups].map(([text, names]) => `${line}\n${names.join("\n")}\n${line}\n\n${text}\n`);
mkdirSync(dirname(output), { recursive: true });
writeFileSync(output, `Better Record contains the software below. Thank you to its authors.\n\n${body.join("\n")}`);
console.log(`${all.length} packages, ${groups.size} texts`);
