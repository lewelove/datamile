// The HTTP benchmark: POST /api/reload and POST /api/reset on a running Daemon.

import { runHyperfine } from "./hyperfine";
import { assertDaemon, prepareDaemonUrl, shellEscape } from "./lib";
import type { BenchOptions } from "./options";

export async function runServer(options: BenchOptions): Promise<void> {
  const baseUrl = prepareDaemonUrl(options.url);
  await assertDaemon(baseUrl, options.host);

  const hostHeader = options.host
    ? `-H ${shellEscape(`Host: ${options.host}`)}`
    : "";
  const reload = `curl --noproxy '*' --fail -s -o /dev/null ${hostHeader} -X POST ${shellEscape(`${baseUrl}/api/reload`)}`;
  const reset = `curl --noproxy '*' --fail -s -o /dev/null ${hostHeader} -X POST ${shellEscape(`${baseUrl}/api/reset`)}`;

  await runHyperfine(
    [
      { name: "POST /api/reload", command: reload },
      { name: "POST /api/reset", command: reset },
    ],
    options.runs,
    options.warmup,
  );
}
