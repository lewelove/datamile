import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { sync } from "../../src/library/sync.svelte.ts";
import type { WsMessage } from "../../src/types.ts";

let sent: string[] = [];

beforeEach(() => {
  sent = [];
  sync.reset();
  sync.isReady = true;
  sync.attachSocket({
    readyState: WebSocket.OPEN,
    send: (text: string) => {
      sent.push(text);
    },
    close: () => {}
  } as unknown as WebSocket);
});

afterEach(() => {
  sync.reset();
});

describe("sync send", () => {
  // A typed message leaves as its JSON text through the owner method.
  test("serializes one typed message", () => {
    const message: WsMessage = {
      type: "VIEW_REQUEST",
      view: "grid",
      predicate: { media: "album" }
    };

    sync.send(message);

    expect(JSON.parse(sent[0] ?? "null")).toEqual(message);
  });

  // A socket that is not ready drops the message.
  test("drops a message before the socket is ready", () => {
    sync.isReady = false;

    sync.send({ type: "VIEW_REQUEST", view: "grid", predicate: false });

    expect(sent).toEqual([]);
  });
});
