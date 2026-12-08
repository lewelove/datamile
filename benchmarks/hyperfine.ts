// One command pair for hyperfine.

export interface HyperfineCommand {
  name: string;
  command: string;
}

/// Runs hyperfine with inherited output and fails when it fails.
export async function runHyperfine(
  commands: HyperfineCommand[],
  runs: number,
  warmup: number,
): Promise<void> {
  if (!Bun.which("hyperfine")) {
    throw new Error("hyperfine is not on PATH. Run this inside devenv shell.");
  }

  const args = ["--warmup", String(warmup), "--runs", String(runs)];
  for (const command of commands) {
    args.push("--command-name", command.name, command.command);
  }

  const child = Bun.spawn(["hyperfine", ...args], {
    stdin: "inherit",
    stdout: "inherit",
    stderr: "inherit",
  });
  const code = await child.exited;

  if (code !== 0) {
    throw new Error(`hyperfine exited with ${code}`);
  }
}
