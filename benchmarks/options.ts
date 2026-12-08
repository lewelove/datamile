// The one option shape every benchmark runner takes.

export type Suite = "compile" | "server" | "ws";

export interface BenchOptions {
  config: string;
  path: string | null;
  jobs: number | null;
  url: string;
  host: string | null;
  runs: number;
  warmup: number;
}
