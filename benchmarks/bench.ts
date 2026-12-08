#!/usr/bin/env bun
// The one entry point for the benchmark suite.

import { runCompile } from "./compile";
import { runServer } from "./server";
import { runWs } from "./ws";
import type { BenchOptions, Suite } from "./options";

const SUITES: Suite[] = ["compile", "server", "ws"];

function nextValue(argv: string[], index: number, flag: string): string {
  const value = argv[index];
  if (value === undefined) {
    throw new Error(`${flag} needs a value`);
  }
  return value;
}

function parseCount(
  value: string,
  flag: string,
  minimum: number,
): number {
  const count = Number(value);
  if (!Number.isInteger(count) || count < minimum) {
    throw new Error(`${flag} needs a whole number of at least ${minimum}`);
  }
  return count;
}

function parseSuite(value: string): Suite {
  if (!SUITES.includes(value as Suite)) {
    throw new Error(`unknown suite: ${value}. Use compile, server or ws.`);
  }
  return value as Suite;
}

function parseArgs(argv: string[]): { suite: Suite; options: BenchOptions } {
  const home = process.env.HOME;
  if (!home) {
    throw new Error("HOME is not set");
  }

  const options: BenchOptions = {
    config: `${home}/.config/datamile`,
    path: null,
    jobs: null,
    url: "http://127.0.0.1:8000",
    host: null,
    runs: 10,
    warmup: 3,
  };
  let suite: Suite | null = null;

  for (let index = 0; index < argv.length; index++) {
    const arg = argv[index];
    switch (arg) {
      case "--config":
        options.config = nextValue(argv, ++index, arg);
        break;
      case "--path":
        options.path = nextValue(argv, ++index, arg);
        break;
      case "--jobs":
        options.jobs = parseCount(nextValue(argv, ++index, arg), arg, 1);
        break;
      case "--url":
        options.url = nextValue(argv, ++index, arg);
        break;
      case "--host":
        options.host = nextValue(argv, ++index, arg);
        break;
      case "--runs":
        options.runs = parseCount(nextValue(argv, ++index, arg), arg, 1);
        break;
      case "--warmup":
        options.warmup = parseCount(nextValue(argv, ++index, arg), arg, 0);
        break;
      case "--help":
        printHelp();
        process.exit(0);
      default:
        if (arg.startsWith("-")) {
          throw new Error(`unknown argument: ${arg}`);
        }
        if (suite !== null) {
          throw new Error(`only one suite can be named, got ${arg}`);
        }
        suite = parseSuite(arg);
    }
  }

  if (suite === null) {
    throw new Error("name a suite: compile, server or ws");
  }

  return { suite, options };
}

function printHelp(): void {
  console.log(`Usage: bench <compile|server|ws> [options]

Runs one benchmark suite. Bun spawns hyperfine for the command benchmarks.

  --config <dir>   Configuration directory for compile. Default: ~/.config/datamile
  --path <path>    Media root for compile. Required for the compile suite.
  --jobs <N>       Extra compile worker count to compare.
  --url <url>      Daemon URL for server and ws. Default: http://127.0.0.1:8000
  --host <name>    Host header for the guard when the URL uses another address.
  --runs <N>       Timed runs per command. Default: 10
  --warmup <N>     Warmup runs per command. Default: 3
  --help           Print this help.

Examples:
  bench compile --path ~/library
  bench server --url http://10.0.2.2:8000 --host 127.0.0.1:8000
  bench ws --url http://127.0.0.1:8000`);
}

async function main(): Promise<void> {
  const { suite, options } = parseArgs(Bun.argv.slice(2));

  if (suite === "compile") {
    await runCompile(options);
  } else if (suite === "server") {
    await runServer(options);
  } else {
    await runWs(options);
  }
}

try {
  await main();
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exit(1);
}
