import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

process.chdir(fileURLToPath(new URL("../", import.meta.url)));
const target = process.env.TAURI_ENV_TARGET_TRIPLE || "x86_64-pc-windows-msvc";
const cargo = (...args) => execFileSync("cargo", args, { encoding: "utf8", maxBuffer: 8 * 1024 * 1024 });
const metadata = JSON.parse(cargo("metadata", "--locked", "--offline", "--format-version", "1",
  "--filter-platform", target, "--features", "oxidex-desktop/custom-protocol"));
const tree = cargo("tree", "--locked", "--offline", "--edges", "normal", "--prefix", "none",
  "--package", "oxidex-desktop", "--features", "custom-protocol", "--target", target);
const runtime = new Set(tree.trim().split(/\r?\n/).map((line) => line.split(" ", 2).join(" ")));
const notices = new Map();

function record(label, source, directory, extraFiles = []) {
  const files = new Set(extraFiles);
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    if (entry.isFile() && /^(licen[cs]e|copying|notice|copyright|unlicense)/i.test(entry.name)) {
      files.add(join(directory, entry.name));
    }
  }
  if (!files.size) throw new Error(`Missing license text for ${label} in ${directory}`);
  for (const file of [...files].sort()) {
    const terms = readFileSync(file, "utf8").trim();
    if (!terms) throw new Error(`Empty license text for ${label}`);
    const owners = notices.get(terms) ?? [];
    owners.push(`${label} · ${basename(file)}${source ? ` · ${source}` : ""}`);
    notices.set(terms, owners);
  }
}

for (const crate of metadata.packages) {
  if (!runtime.delete(`${crate.name} v${crate.version}`) || metadata.workspace_members.includes(crate.id)) continue;
  const directory = dirname(crate.manifest_path);
  const files = crate.license_file ? [join(directory, crate.license_file)] : [];
  if (`${crate.name}@${crate.version}` === "selectors@0.41.0") files.push("licenses/MPL-2.0.txt");
  if (`${crate.name}@${crate.version}` === "keyed_priority_queue@0.4.2") files.push("licenses/keyed-priority-queue-MIT.txt");
  if (`${crate.name}@${crate.version}` === "mongodb-internal-macros@3.11.0") files.push("vendor/mongodb/LICENSE");
  if (["webview2-com@0.39.1", "webview2-com-sys@0.39.1", "webview2-com-macros@0.8.1"]
    .includes(`${crate.name}@${crate.version}`)) files.push("licenses/webview2-rs-MIT.txt");
  if (`${crate.name}@${crate.version}` === "webview2-com-sys@0.39.1") {
    files.push("licenses/WebView2-SDK-LICENSE.txt", "licenses/WebView2-SDK-NOTICE.txt");
  }
  const source = crate.source?.startsWith("registry+") ? `https://crates.io/crates/${crate.name}/${crate.version}` : crate.repository;
  record(`${crate.name} ${crate.version} (${crate.license ?? "see terms"})`, source, directory, files);
}
if (runtime.size) throw new Error(`Unresolved runtime notices: ${[...runtime].join(", ")}`);

const lock = JSON.parse(readFileSync("package-lock.json", "utf8"));
for (const [path, pkg] of Object.entries(lock.packages)) {
  if (!path.startsWith("node_modules/") || pkg.dev) continue;
  const manifest = JSON.parse(readFileSync(join(path, "package.json"), "utf8"));
  if (manifest.version !== pkg.version) throw new Error(`Run npm ci before packaging ${manifest.name}`);
  record(`${manifest.name} ${manifest.version} (${manifest.license})`,
    `https://www.npmjs.com/package/${manifest.name}/v/${manifest.version}`, path);
}

mkdirSync("target", { recursive: true });
writeFileSync("target/oxidex-third-party-notices.txt", [
  `Oxidex third-party notices\nWindows target: ${target}\n`,
  ...[...notices].map(([terms, owners]) => `${owners.sort().join("\n")}\n\n${terms}\n`),
].join("\n"));
