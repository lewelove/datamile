// The compile benchmark: one worker against the default pool.

import { runHyperfine, type HyperfineCommand } from "./hyperfine";
import { repoRoot, shellEscape } from "./lib";
import type { BenchOptions } from "./options";

export async function runCompile(options: BenchOptions): Promise<void> {
  if (!options.path) {
    throw new Error("compile needs --path");
  }

  const binary = `${repoRoot}/target/release/datamile`;
  if (!(await Bun.file(binary).exists())) {
    throw new Error(`${binary} is missing. Run: devenv shell -- build`);
  }

  const base = [
    shellEscape(binary),
    "--silent",
    "--config",
    shellEscape(options.config),
    "compile",
    shellEscape(options.path),
  ].join(" ");

  const commands: HyperfineCommand[] = [
    { name: "compile -j 1", command: `${base} -j 1 --pretty >/dev/null` },
    { name: "compile default", command: `${base} --pretty >/dev/null` },
  ];

  if (options.jobs !== null) {
    commands.push({
      name: `compile -j ${options.jobs}`,
      command: `${base} -j ${options.jobs} --pretty >/dev/null`,
    });
  }

  await runHyperfine(commands, options.runs, options.warmup);
}
