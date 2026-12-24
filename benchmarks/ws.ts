// Measure /ws delivery and View query latency against a running daemon.
//
// The runner reads INIT and its SESSIONS frame, then sends the first Preset's
// predicate, sequence, and split to POST /api/view, so it works with any
// configuration.

import type { ViewRequest, WsMessage } from "../interfaces/web-app/src/types";
import { prepareDaemonUrl } from "./lib";
import type { BenchOptions } from "./options";

type InitFrame = Extract<WsMessage, { type: "INIT" }>;
type FrameType = WsMessage["type"];

interface FirstFrame {
  frame: WsMessage;
  deliveryMs: number;
  parseMs: number;
}

interface Row {
  label: string;
  min: number;
  median: number;
  p95: number;
  max: number;
}

interface Waiter {
  type: FrameType;
  resolve: (frame: WsMessage) => void;
  reject: (error: Error) => void;
}

class FrameStream {
  private readonly queue: WsMessage[] = [];
  private readonly waiters: Waiter[] = [];
  private firstResolve: ((frame: FirstFrame) => void) | null = null;
  private firstReject: ((error: Error) => void) | null = null;
  private closed = false;
  readonly opened: Promise<FirstFrame>;

  constructor(
    private readonly socket: WebSocket,
    openedAt: number,
  ) {
    this.opened = new Promise((resolve, reject) => {
      this.firstResolve = resolve;
      this.firstReject = reject;
    });

    socket.addEventListener("message", (event) => {
      const arrivedAt = performance.now();
      const frame = JSON.parse(messageText(event.data)) as WsMessage;
      const parsedAt = performance.now();

      if (this.firstResolve) {
        const resolve = this.firstResolve;
        this.firstResolve = null;
        this.firstReject = null;
        resolve({
          frame,
          deliveryMs: arrivedAt - openedAt,
          parseMs: parsedAt - arrivedAt,
        });
        return;
      }

      const waiterIndex = this.waiters.findIndex(
        (waiter) => waiter.type === frame.type,
      );
      if (waiterIndex >= 0) {
        const [waiter] = this.waiters.splice(waiterIndex, 1);
        waiter.resolve(frame);
        return;
      }

      this.queue.push(frame);
    });

    socket.addEventListener("error", () => {
      this.fail(new Error("the socket failed"));
    });
    socket.addEventListener("close", () => {
      this.fail(new Error("the socket closed"));
    });
  }

  private fail(error: Error): void {
    this.closed = true;

    if (this.firstReject) {
      const reject = this.firstReject;
      this.firstResolve = null;
      this.firstReject = null;
      reject(error);
    }

    for (const waiter of this.waiters.splice(0)) {
      waiter.reject(error);
    }
  }

  discard(type: FrameType): void {
    for (let index = this.queue.length - 1; index >= 0; index--) {
      if (this.queue[index].type === type) {
        this.queue.splice(index, 1);
      }
    }
  }

  next(type: FrameType, timeoutMs = 60_000): Promise<WsMessage> {
    const queuedIndex = this.queue.findIndex((frame) => frame.type === type);
    if (queuedIndex >= 0) {
      return Promise.resolve(this.queue.splice(queuedIndex, 1)[0]);
    }

    if (this.closed) {
      return Promise.reject(new Error("the socket closed"));
    }

    return new Promise((resolve, reject) => {
      let timer: ReturnType<typeof setTimeout> | undefined;
      const waiter: Waiter = {
        type,
        resolve: (frame) => {
          if (timer !== undefined) {
            clearTimeout(timer);
          }
          resolve(frame);
        },
        reject: (error) => {
          if (timer !== undefined) {
            clearTimeout(timer);
          }
          reject(error);
        },
      };

      timer = setTimeout(() => {
        const index = this.waiters.indexOf(waiter);
        if (index >= 0) {
          this.waiters.splice(index, 1);
        }
        reject(new Error(`timed out waiting for ${type}`));
      }, timeoutMs);

      this.waiters.push(waiter);
    });
  }
}

function messageText(data: unknown): string {
  if (typeof data === "string") {
    return data;
  }
  if (data instanceof Uint8Array) {
    return new TextDecoder().decode(data);
  }
  if (data instanceof ArrayBuffer) {
    return new TextDecoder().decode(data);
  }
  throw new Error(`unsupported /ws frame data: ${typeof data}`);
}

async function postJson(
  baseUrl: string,
  path: string,
  body: ViewRequest,
  hostHeader: string | null,
): Promise<number> {
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
  };
  if (hostHeader) {
    headers.Host = hostHeader;
  }

  const startedAt = performance.now();
  const response = await fetch(`${baseUrl}${path}`, {
    method: "POST",
    headers,
    body: JSON.stringify(body),
  });
  if (!response.ok) {
    throw new Error(`${path} answered ${response.status}`);
  }
  await response.json();
  return performance.now() - startedAt;
}

async function postAndWait(
  stream: FrameStream,
  baseUrl: string,
  path: string,
  eventType: FrameType,
  hostHeader: string | null,
): Promise<number> {
  stream.discard(eventType);

  const headers: Record<string, string> = {};
  if (hostHeader) {
    headers.Host = hostHeader;
  }

  const startedAt = performance.now();
  let arrivedAt = 0;
  const eventPromise = stream.next(eventType).then((frame) => {
    arrivedAt = performance.now();
    return frame;
  });
  const responsePromise = fetch(`${baseUrl}${path}`, {
    method: "POST",
    headers,
  }).then((response) => {
    if (!response.ok) {
      throw new Error(`${path} answered ${response.status}`);
    }
    return response;
  });

  await Promise.all([eventPromise, responsePromise]);

  return arrivedAt - startedAt;
}

async function measure(
  label: string,
  run: () => Promise<number>,
  runs: number,
  warmup: number,
): Promise<Row> {
  for (let index = 0; index < warmup; index++) {
    await run();
  }

  const samples: number[] = [];
  for (let index = 0; index < runs; index++) {
    samples.push(await run());
  }

  return { label, ...summarize(samples) };
}

function summarize(samples: number[]): Omit<Row, "label"> {
  const sorted = [...samples].sort((left, right) => left - right);
  const at = (quantile: number) => {
    const index = Math.floor((sorted.length - 1) * quantile);
    return sorted[index];
  };

  return {
    min: sorted[0],
    median: at(0.5),
    p95: at(0.95),
    max: sorted[sorted.length - 1],
  };
}

function printTable(rows: Row[]): void {
  const header = ["operation", "min ms", "median ms", "p95 ms", "max ms"];
  const body = rows.map((row) => [
    row.label,
    row.min.toFixed(2),
    row.median.toFixed(2),
    row.p95.toFixed(2),
    row.max.toFixed(2),
  ]);
  const widths = header.map((cell, column) =>
    Math.max(cell.length, ...body.map((line) => line[column].length)),
  );
  const format = (cells: string[]) =>
    cells.map((cell, column) => cell.padEnd(widths[column])).join("  ");

  console.log(format(header));
  for (const line of body) {
    console.log(format(line));
  }
}

export async function runWs(options: BenchOptions): Promise<void> {
  const baseUrl = prepareDaemonUrl(options.url);
  const wsUrl = `${baseUrl.replace(/^http/, "ws")}/ws`;
  console.log(`socket: ${wsUrl}`);

  const socket = new WebSocket(wsUrl);
  const openedAt = performance.now();
  const stream = new FrameStream(socket, openedAt);
  const first = await stream.opened;

  if (first.frame.type !== "INIT") {
    throw new Error(`expected INIT, got ${first.frame.type}`);
  }

  const init: InitFrame = first.frame;
  const sessions = await stream.next("SESSIONS");
  if (sessions.type !== "SESSIONS" || sessions.revision !== init.revision) {
    throw new Error("expected SESSIONS after INIT at the INIT revision");
  }
  const preset = init.presets
    ? Object.values(init.presets).flatMap((presets) => Object.values(presets))[0]
    : undefined;
  const request: ViewRequest = {};
  if (preset?.predicate !== undefined) {
    request.predicate = preset.predicate;
  }
  if (preset?.sequence !== undefined) {
    request.sequence = preset.sequence;
  }
  if (preset?.split !== undefined) {
    request.split = preset.split;
  }

  const rows: Row[] = [
    { label: "INIT delivery", ...summarize([first.deliveryMs]) },
    { label: "INIT parse", ...summarize([first.parseMs]) },
    await measure(
      "POST /api/view",
      () => postJson(baseUrl, "/api/view", request, options.host),
      options.runs,
      options.warmup,
    ),
  ];

  rows.push(
    await measure(
      "POST /api/reload",
      () => postAndWait(stream, baseUrl, "/api/reload", "CONFIG_UPDATE", options.host),
      options.runs,
      options.warmup,
    ),
  );
  rows.push(
    await measure(
      "POST /api/reset",
      () => postAndWait(stream, baseUrl, "/api/reset", "CONFIG_UPDATE", options.host),
      options.runs,
      options.warmup,
    ),
  );

  socket.close();
  printTable(rows);
}
