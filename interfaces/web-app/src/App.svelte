<script lang="ts">
import { onMount } from "svelte";
import { view } from "./library/view.svelte.ts";
import { collection } from "./library/collection.svelte.ts";
import { initApp } from "./library/init.ts";
import { nav, setTab } from "./navigation.svelte.ts";
import { executeAction } from "./api.ts";
import { actionShortcut, albumTargets, runPlaybackShortcut } from "./library/actions.ts";
import { nowPlaying } from "./library/nowPlaying.svelte.ts";
import { player } from "./modules/player.svelte.ts";

import HomeView from "./modules/HomeView/HomeView.svelte";
import QueueView from "./modules/QueueView/QueueView.svelte";

const tabOrder: Record<string, number> = { home: 1, queue: 2 };
let currentTab = $state(nav.activeTab);
let retentionTab: string | null = $state(null);
let instantTab: string | null = $state(null);

$effect(() => {
  if (nav.activeTab !== currentTab) {
    const oldTab = currentTab;
    const newTab = nav.activeTab;

    if (tabOrder[newTab] > tabOrder[oldTab]) {
      retentionTab = oldTab;
      instantTab = null;
      setTimeout(() => {
        if (retentionTab === oldTab) retentionTab = null;
      }, 100);
    } else {
      retentionTab = null;
      instantTab = newTab;
      setTimeout(() => {
        if (instantTab === newTab) instantTab = null;
      }, 100);
    }

    currentTab = newTab;
  }
});

let isHomeActive = $derived(currentTab === "home");
let isQueueActive = $derived(currentTab === "queue");

let isHomeVisible = true;
let isQueueVisible = $derived(currentTab === "queue" || retentionTab === "queue");

let isQueueInstant = $derived(instantTab === "queue");

// The drawer only exists on the home tab; on queue the visible album is the playing one.
let isModalVisible = $derived(!!view.focusedAlbum && isHomeActive);
let shortcutAlbumId = $derived(
  isHomeActive && view.focusedTarget?.media === "album" ? view.focusedTarget.id : nowPlaying.mediaId
);

function handleKeydown(e: KeyboardEvent) {
  if (["INPUT", "TEXTAREA"].includes(document.activeElement?.tagName ?? "")) return;

  const shortcut = actionShortcut(e, collection.snapshot.actions);
  if (shortcut) {
    e.preventDefault();
    e.stopPropagation();
    if (shortcut.albumTargeted) {
      if (shortcutAlbumId) {
        executeAction(shortcut.name, albumTargets(shortcutAlbumId)).catch(() => {});
      }
      return;
    }
    executeAction(shortcut.name).catch(() => {});
    return;
  }

  if (e.code === "Space") {
    if (runPlaybackShortcut(e.code, collection.snapshot.actions, player.hasMpd)) {
      e.preventDefault();
      e.stopPropagation();
    }
    return;
  }

  const lowerKey = e.key.toLowerCase();

  if (lowerKey === "escape" && isModalVisible) {
    e.preventDefault();
    e.stopPropagation();
    view.closeFocus();
    return;
  }

  if (lowerKey === "1" || lowerKey === "h") {
    if (nav.activeTab !== "home") {
      setTab("home");
    } else {
      view.refreshGrid();
      view.persistState();
    }
  }
  if (lowerKey === "2" || lowerKey === "q") {
    setTab("queue");
  }
}

function handleFocusIn(e: FocusEvent) {
  if (!e.target) {
    return;
  }
  const target = e.target as HTMLElement;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || target === document.body) {
    return;
  }
  document.body.focus({ preventScroll: true });
}

onMount(() => {
  initApp();
});
</script>

<svelte:window onkeydowncapture={handleKeydown} onfocusincapture={handleFocusIn} />

<main tabindex="-1">
  <div
    class={["view-layer home", { visible: isHomeVisible, active: isHomeActive }]}
    aria-hidden={!isHomeActive}
  >
    <HomeView />
  </div>

  <div
    class={[
      "view-layer queue",
      {
        visible: isQueueVisible,
        active: isQueueActive,
        instant: isQueueInstant
      }
    ]}
    aria-hidden={!isQueueActive}
  >
    <QueueView />
  </div>
</main>

<style>
:root {
  --nav-height: 80px;
  --trigger-size: 24px;
}

main {
  position: relative;
  width: 100%;
  height: 100%;
  overflow: hidden;
  background-color: var(--bg-main);
  outline: none;
}

.view-layer {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  display: flex;
  flex-direction: row;
  overflow: hidden;
  opacity: 0;
  visibility: hidden;
  pointer-events: none;
}

.view-layer.visible {
  opacity: 1;
  visibility: visible;
}

.view-layer.active {
  pointer-events: auto;
}

.view-layer.home {
  z-index: 1;
  background-color: var(--bg-main);
}

.view-layer.queue {
  z-index: 2;
  background-color: var(--bg-panel);
}

.view-layer.queue,
.view-layer.queue.visible {
  transition:
    opacity 50ms ease,
    visibility 50ms ease;
}
</style>
