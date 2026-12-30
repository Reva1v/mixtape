// Mutation check of one TypeScript file: breaks it one small mistake at a time and runs its tests.
//   node .claude/skills/mutants/scripts/ts-mutants.mjs pc|phone <file> <test file>...     paths from ui/ or the phone's root
// Works on copies in a temp folder (node_modules by junction); the checkout is only read. Prints the survivors.
import { spawn } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, symlinkSync, unlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const [kind, file, ...tests] = process.argv.slice(2);
const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../../../..");
const root = { pc: join(repo, "ui"), phone: resolve(repo, "../mixtape-android") }[kind];
if (!root || !file || !tests.length || !existsSync(join(root, file))) throw new Error("usage: ts-mutants.mjs pc|phone <file> <test file>...");

const src = readFileSync(join(root, file), "utf8");
const lines = src.split("\n");
const swap = [
  [/===/g, "!=="], [/!==/g, "==="], [/&&/g, "||"], [/\|\|/g, "&&"], [/ \?\? /g, " && "],
  [/ < /g, " <= "], [/ > /g, " >= "], [/ <= /g, " < "], [/ >= /g, " > "], [/ \+ /g, " - "], [/ - /g, " + "],
  [/\btrue\b/g, "false"], [/\bfalse\b/g, "true"], [/\b\d+\b/g, (m) => String(+m + 1)],
  [/\bif \((.*)\)(?= |$)/g, (_, a) => `if (!(${a}))`],
  [/\breturn (?!;)([^;{]+);/g, () => "return undefined as any;"],
  [/\bawait /g, ""], [/\.filter\(/g, ".map("], [/([^=!<>])!(?=[a-zA-Z(])/g, (_, a) => a],
];
const mutants = [];
let comment = false;
lines.forEach((line, n) => {
  const t = line.trim();
  if (t.startsWith("/*")) comment = true;
  const skip = comment || t.startsWith("//") || t.startsWith("*") || /^(import|export type|type|interface|\})/.test(t);
  if (t.includes("*/")) comment = false;
  if (skip) return;
  const code = line.replace(/\/\/ .*$/, "");
  for (const [re, by] of swap)
    for (const m of code.matchAll(re)) {
      const broken = code.slice(0, m.index) + (typeof by === "string" ? by : by(...m)) + code.slice(m.index + m[0].length);
      if (broken !== code) mutants.push([n, broken]);
    }
  if (/^[\w.]+(\?\.)?\(.*\);$/.test(t) || /^[\w.\[\]]+ = [^;]+;$/.test(t)) mutants.push([n, "/* deleted */"]);
});

const temp = mkdtempSync(join(tmpdir(), "ts-mutants-"));
const copies = [0, 1, 2, 3].map((i) => join(temp, String(i)));
const run = (dir) =>
  new Promise((r) => {
    const args = kind === "pc" ? ["node_modules/vitest/vitest.mjs", "run", ...tests] : ["--test", ...tests];
    const p = spawn(process.execPath, args, { cwd: dir, stdio: "ignore" });
    const stuck = setTimeout(() => p.kill(), 40_000);
    p.on("close", (code) => (clearTimeout(stuck), r(code !== 0)));
  });
let red = false;
try {
  for (const dir of copies) {
    mkdirSync(dir);
    for (const name of readdirSync(root)) {
      if (/^(node_modules|dist|target|src-tauri|specs|docs|\..*)$/.test(name)) continue;
      const from = join(root, name);
      if (statSync(from).isDirectory() || statSync(from).size < 1e6) cpSync(from, join(dir, name), { recursive: true });
    }
    symlinkSync(join(root, "node_modules"), join(dir, "node_modules"), "junction");
  }
  red = await run(copies[0]);
  if (red) console.log(`${file}: the tests are red before any mutation`);
  else {
    let next = 0;
    let caught = 0;
    const alive = [];
    await Promise.all(
      copies.map(async (dir) => {
        while (next < mutants.length) {
          const [n, broken] = mutants[next++];
          writeFileSync(join(dir, file), lines.with(n, broken).join("\n"));
          if (await run(dir)) caught++;
          else alive.push([n, `${n + 1}: ${lines[n].trim()}  =>  ${broken.trim()}`]);
        }
      }),
    );
    console.log(`${file}: ${caught}/${mutants.length} caught`);
    alive.sort((a, b) => a[0] - b[0]).forEach(([, text]) => console.log(text));
  }
} finally {
  // The junctions go first, so nothing can follow them into the real node_modules.
  for (const dir of copies) {
    try {
      unlinkSync(join(dir, "node_modules"));
    } catch {}
  }
  if (copies.every((dir) => !existsSync(join(dir, "node_modules")))) rmSync(temp, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });
  else console.log(`left behind, a junction did not go: ${temp}`);
}
process.exit(red ? 1 : 0);
