import type { ActionTarget, ViewRequest, ViewResponse } from "./types.ts";

export function getSocketUrl(): string {
  const protocol = window.location.protocol === "https:" ? "wss:" : "ws:";
  const host = import.meta.env.VITE_DATAMILE_HOST || "127.0.0.1:8000";
  return `${protocol}//${host}/ws`;
}

/**
 * Where one Image derivative lives.
 *
 * `memory` keeps the derivative on the daemon side only, and `disk` also saves
 * it there, so the next request for the same URL is served from a file.
 */
export type DerivativeCache = "memory" | "disk";

/**
 * The URL of one Image derivative.
 *
 * `size` asks the daemon to resize the master to that many pixels. Without it
 * the daemon converts the master pixels as they are. `filter` names the resize
 * filter and only matters with `size`. `cache` says whether the daemon saves
 * the result on disk.
 *
 * An empty address builds no URL, because there is no image to ask for.
 */
export function imageUrl(
  address: string,
  {
    size,
    filter,
    cache = "memory"
  }: { size?: number; filter?: string; cache?: DerivativeCache } = {}
): string {
  if (!address) {
    return "";
  }

  const params = new URLSearchParams();
  if (size !== undefined) {
    params.set("size", String(size));
  }
  if (filter !== undefined) {
    params.set("filter", filter);
  }
  if (cache === "disk") {
    params.set("cache", "true");
  }

  const query = params.toString();
  return `/api/images/${address}.bmp${query ? `?${query}` : ""}`;
}

/**
 * Reads one JSON response and throws the daemon error on a non-2xx status.
 *
 * Every helper uses this function, so an error body never becomes a success
 * value.
 */
async function responseJson(response: Response, fallback: string): Promise<unknown> {
  if (!response.ok) {
    const body = (await response.json().catch(() => null)) as { error?: string } | null;
    throw new Error(body?.error || `${fallback} with ${response.status}`);
  }
  return await response.json();
}

/**
 * Sends one View request and returns the ordered targets, trees, and buckets.
 *
 * A rejected request throws, so the caller never renders a stale screen as if
 * it were the new answer.
 */
export async function postView(request: ViewRequest): Promise<ViewResponse> {
  const response = await fetch("/api/view", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(request)
  });
  return (await responseJson(response, "View request failed")) as ViewResponse;
}

export async function playMedia(
  type: string,
  id: string,
  opts: { start?: number; count?: number; offset?: number } = {}
): Promise<unknown> {
  const encodedId = encodeURIComponent(id);
  const params = new URLSearchParams();
  if (opts.start !== undefined) {
    params.set("start", String(opts.start));
  }
  if (opts.count !== undefined) {
    params.set("count", String(opts.count));
  }
  if (opts.offset !== undefined) {
    params.set("offset", String(opts.offset));
  }
  const query = params.toString();
  const suffix = query ? `?${query}` : "";
  const response = await fetch(`/api/media/${type}/play/${encodedId}${suffix}`, {
    method: "POST"
  });
  return await responseJson(response, "Playback request failed");
}

export async function queueMedia(
  type: string,
  id: string,
  opts: { start?: number; count?: number } = {}
): Promise<unknown> {
  const encodedId = encodeURIComponent(id);
  const params = new URLSearchParams();
  if (opts.start !== undefined) {
    params.set("start", String(opts.start));
  }
  if (opts.count !== undefined) {
    params.set("count", String(opts.count));
  }
  const query = params.toString();
  const suffix = query ? `?${query}` : "";
  const response = await fetch(`/api/media/${type}/queue/${encodedId}${suffix}`, {
    method: "POST"
  });
  return await responseJson(response, "Queue request failed");
}

export async function jumpToQueueIndex(index: string | number): Promise<unknown> {
  const response = await fetch(`/api/playback/jump/${index}`, { method: "POST" });
  return await responseJson(response, "Playback request failed");
}

/**
 * Runs one action in the daemon against every target.
 *
 * An empty target list runs the action once with no target. `options` is
 * either a list or `null`.
 */
export async function executeAction(
  name: string,
  targets: ActionTarget[] = [],
  options: string[] | null = null
): Promise<unknown> {
  const response = await fetch("/api/x", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name, targets, options, execute: true })
  });
  return await responseJson(response, "Action request failed");
}

export async function updateMedia(type: string, id: string): Promise<unknown> {
  const encodedId = encodeURIComponent(id);
  const response = await fetch(`/api/media/${type}/update/${encodedId}`, { method: "POST" });
  return await responseJson(response, "Media update failed");
}
