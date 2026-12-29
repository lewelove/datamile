import { socketUrl } from "../api.ts";
import type { WsMessage } from "../types.ts";

class SyncEngine extends EventTarget {
  private ws: WebSocket | null = null;
  isReady: boolean = $state(false);
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;

  connect() {
    if (
      this.ws &&
      (this.ws.readyState === WebSocket.OPEN || this.ws.readyState === WebSocket.CONNECTING)
    ) {
      return;
    }

    this.reset();

    const socket = new WebSocket(socketUrl());

    socket.onopen = () => {
      this.isReady = false;
      this.dispatchEvent(new Event("open"));
    };

    socket.onmessage = async (event: MessageEvent) => {
      try {
        const raw = event.data instanceof Blob ? await event.data.text() : event.data;
        const data = JSON.parse(raw);
        if (data?.type === "INIT") {
          this.isReady = true;
        }
        this.dispatchEvent(new CustomEvent("message", { detail: data }));
      } catch {}
    };

    socket.onclose = () => {
      this.isReady = false;
      this.ws = null;
      this.dispatchEvent(new Event("close"));
      this.scheduleReconnect();
    };

    socket.onerror = () => {
      socket.close();
    };

    this.attachSocket(socket);
  }

  private scheduleReconnect() {
    if (this.reconnectTimer) {
      return;
    }
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      this.connect();
    }, 2000);
  }

  send(message: WsMessage) {
    if (!this.isReady) {
      return;
    }
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      this.ws.send(JSON.stringify(message));
    }
  }

  /** Closes the socket so the reconnect timer starts a fresh session. */
  close() {
    this.ws?.close();
  }

  /** Clears the socket state before a fresh connection starts. */
  reset() {
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    this.ws = null;
    this.isReady = false;
  }

  /** Attaches the socket this owner drives. */
  attachSocket(socket: WebSocket | null) {
    this.ws = socket;
  }
}

export const sync = new SyncEngine();
