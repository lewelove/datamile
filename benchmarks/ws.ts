// Measure /ws delivery and query latency against a running daemon.
//
// The runner reads the manifest from INIT and derives the library, grouper,
// order and shelf names from it, so it works with any configuration.

import type { LogicManifest, WsMessage } from "../interfaces/web-app/src/types";
import { prepareDaemonUrl } from "./lib";
import type { BenchOptions } from "./options";

type JsonObject = Record<string, unknown>;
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

  send(request: JsonObject): void {
    this.socket.send(JSON.stringify(request));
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

function firstKey<T>(
  order: string[] | undefined,
  map: Record<string, T> | undefined,
): string | null {
  if (order && order.length > 0) {
    return order[0];
  }
  const keys = Object.keys(map ?? {});
  return keys.length > 0 ? keys[0] : null;
}

async function query(
  stream: FrameStream,
  request: JsonObject,
  responseType: FrameType,
): Promise<number> {
  const startedAt = performance.now();
  stream.send(request);
  await stream.next(responseType);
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
  const manifest: LogicManifest = init.manifest ?? {};
  const libraryKey = firstKey(manifest.libraries_order, manifest.libraries);
  const library = libraryKey ? manifest.libraries?.[libraryKey] : undefined;
  const grouperKey =
    library?.groupers?.[0] ??
    firstKey(manifest.groupers_order, manifest.groupers);
  const orderKey =
    library?.orders?.[0] ?? firstKey(manifest.orders_order, manifest.orders);
  const shelfKey = firstKey(manifest.shelves_order, manifest.shelves);

  const rows: Row[] = [
    { label: "INIT delivery", ...summarize([first.deliveryMs]) },
    { label: "INIT parse", ...summarize([first.parseMs]) },
  ];

  if (libraryKey) {
    const request: JsonObject = { type: "VIEW_REQUEST", library: libraryKey };
    if (orderKey) {
      request.sort = orderKey;
    }
    rows.push(
      await measure(
        "VIEW_REQUEST",
        () => query(stream, request, "VIEW_DATA"),
        options.runs,
        options.warmup,
      ),
    );
  } else {
    console.log("skip VIEW_REQUEST: INIT has no library");
  }

  if (libraryKey && grouperKey) {
    const request = {
      type: "GROUP_REQUEST",
      library: libraryKey,
      key: grouperKey,
    };
    rows.push(
      await measure(
        "GROUP_REQUEST",
        () => query(stream, request, "GROUP_RESULT"),
        options.runs,
        options.warmup,
      ),
    );
  } else {
    console.log("skip GROUP_REQUEST: INIT has no library or grouper");
  }

  if (shelfKey) {
    const request: JsonObject = { type: "SHELF_REQUEST", shelf: shelfKey };
    if (orderKey) {
      request.order = orderKey;
    }
    rows.push(
      await measure(
        "SHELF_REQUEST",
        () => query(stream, request, "SHELF_DATA"),
        options.runs,
        options.warmup,
      ),
    );
  } else {
    console.log("skip SHELF_REQUEST: INIT has no shelf");
  }

  rows.push(
    await measure(
      "POST /api/reload",
      () => postAndWait(stream, baseUrl, "/api/reload", "LOGIC_UPDATE", options.host),
      options.runs,
      options.warmup,
    ),
  );
  rows.push(
    await measure(
      "POST /api/reset",
      () => postAndWait(stream, baseUrl, "/api/reset", "LOGIC_UPDATE", options.host),
      options.runs,
      options.warmup,
    ),
  );

  socket.close();
  printTable(rows);
}
