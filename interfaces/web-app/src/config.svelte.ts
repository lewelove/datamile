import appConfig from "../config.json";

export type AppConfig = typeof appConfig;

export const config = $state<AppConfig>(structuredClone(appConfig));

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function mergePresent(target: Record<string, unknown>, source: Record<string, unknown>) {
  for (const [key, value] of Object.entries(source)) {
    if (value === undefined) {
      continue;
    }
    const current = target[key];
    if (isRecord(current)) {
      if (isRecord(value)) {
        mergePresent(current, value);
      }
      continue;
    }
    if (!(key in target) || isRecord(value)) {
      continue;
    }
    target[key] = value;
  }
}

/** Returns a copy of one config with each present known key merged in. */
export function mergeConfig(current: AppConfig, newData: Record<string, unknown>): AppConfig {
  const merged = structuredClone(current) as AppConfig;
  mergePresent(merged as unknown as Record<string, unknown>, newData);
  return merged;
}

export function updateConfig(newData: Record<string, unknown> | null | undefined) {
  if (!newData) {
    return;
  }
  Object.assign(config, mergeConfig($state.snapshot(config), newData));
}

if (import.meta.hot) {
  import.meta.hot.accept("../config.json", (mod) => {
    if (mod) {
      const nextConfig = ("default" in mod ? mod.default : mod) as Record<string, unknown>;
      updateConfig(nextConfig);
    }
  });
}
