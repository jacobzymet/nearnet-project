import { spawnSync } from "node:child_process";
import { mkdtemp, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const sourceDir = join(root, "src");

const entries = (await readdir(sourceDir))
  .filter((name) => name.endsWith(".test.ts"))
  .sort()
  .map((name) => join(sourceDir, name));

if (entries.length === 0) {
  console.error("No TypeScript test files found under src/");
  process.exit(1);
}

const outputDir = await mkdtemp(join(tmpdir(), "nearnet-dashboard-tests-"));
try {
  await build({
    entryPoints: entries,
    outdir: outputDir,
    bundle: true,
    platform: "node",
    format: "esm",
    target: "node22",
    outExtension: { ".js": ".mjs" },
    sourcemap: "inline",
    logLevel: "warning",
    define: { "process.env.NN_DASHBOARD_DIR": JSON.stringify(root) },
  });

  const outputs = entries.map((entry) =>
    join(outputDir, basename(entry).replace(/\.ts$/, ".mjs"))
  );
  const result = spawnSync(process.execPath, ["--test", ...outputs], {
    stdio: "inherit",
    cwd: root,
    env: { ...process.env, NN_DASHBOARD_DIR: root },
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    process.exitCode = result.status ?? 1;
  }
} finally {
  await rm(outputDir, { recursive: true, force: true });
}
