// Shared helpers for the benchmark runners.

import { resolve } from "node:path";

/// The repository root, one level above `benchmarks/`.
export const repoRoot = resolve(import.meta.dir, "..");

/// Quotes one value for the `/bin/sh -c` command line hyperfine runs.
export function shellEscape(value: string): string {
  return `'${value.replaceAll("'", "'\\''")}'`;
}

/// Removes the trailing slash and keeps the Daemon requests off a proxy.
export function prepareDaemonUrl(url: string): string {
  const baseUrl = url.replace(/\/+$/, "");
  const daemon = new URL(baseUrl);
  const noProxy = [daemon.hostname, "127.0.0.1", "localhost", "::1"].join(",");
  process.env.NO_PROXY = noProxy;
  process.env.no_proxy = noProxy;

  return baseUrl;
}

