<script lang="ts">
import { SvelteSet } from "svelte/reactivity";
import { view } from "../../library/view.svelte.ts";
import { collection } from "../../library/collection.svelte.ts";
import { menuItems, presetKey } from "../../library/presets.ts";
import type { BucketTreeNode, PresetRef } from "../../types.ts";

let isPresetMenuOpen = $state(false);
let isCabinetMenuOpen = $state(false);
let isFilterMenuOpen = $state(false);
let isSortMenuOpen = $state(false);
let isGroupMenuOpen = $state(false);
const expandedNodes = new SvelteSet<string>();

let isCabinetsMode = $derived(view.isCabinetsMode);
let libraries = $derived(view.libraryPresets);
let cabinets = $derived(view.cabinetPresets);
let shelves = $derived(view.cabinetChildren);
let activeDef = $derived(view.activeDef);
let cabinetDef = $derived(view.cabinetDef);

let filterItems = $derived(
  isCabinetsMode ? [] : menuItems(collection.snapshot.presets, activeDef, "filter")
);
let groupItems = $derived(isCabinetsMode ? [] : menuItems(collection.snapshot.presets, activeDef, "group"));
let orderItems = $derived(
  isCabinetsMode
    ? menuItems(collection.snapshot.presets, cabinetDef, "order")
    : menuItems(collection.snapshot.presets, activeDef, "order")
);

let presetLabel = $derived(view.activePresetLabel);
let cabinetLabel = $derived(view.activeCabinetLabel);
let filterLabel = $derived(
  view.activeFilter
    ? (filterItems.find((item) => item.key === view.activeFilter)?.label ?? view.activeFilter)
    : "Filter"
);
let groupLabel = $derived(
  view.activeSidebarGroup
    ? (groupItems.find((item) => item.key === view.activeSidebarGroup)?.label ??
        view.activeSidebarGroup)
    : ""
);
let sortLabel = $derived(
  view.activeOrder
    ? (orderItems.find((item) => item.key === view.activeOrder)?.label ?? view.activeOrder)
    : isCabinetsMode
      ? "Original"
      : activeDef?.sequence?.order
        ? activeDef.sequence.order
        : "Default"
);

let isReverse = $derived(view.activeReverse === true);
let items = $derived(view.buckets);

function toggleSubView() {
  view.toggleHomeSubView();
}

function selectLibrary(ref: PresetRef) {
  view.selectLibrary(ref);
  document.getElementById("preset-menu")?.hidePopover();
}

function selectCabinet(ref: PresetRef) {
  view.selectCabinet(ref);
  document.getElementById("cabinet-menu")?.hidePopover();
}

function selectShelf(ref: PresetRef) {
  view.selectShelf(ref);
}

function selectFilter(key: string) {
  view.setPresetFilter(key);
  document.getElementById("filter-menu")?.hidePopover();
}

function selectGroup(key: string) {
  view.setSidebarGroup(key);
  document.getElementById("group-menu")?.hidePopover();
}

function selectOrder(key: string) {
  view.setPresetOrder(key);
  document.getElementById("sort-menu")?.hidePopover();
}

function selectCabinetOrder(key: string | null) {
  view.setCabinetOrder(key);
  document.getElementById("sort-menu")?.hidePopover();
}

function selectOrderItem(key: string) {
  if (isCabinetsMode) {
    selectCabinetOrder(key);
  } else {
    selectOrder(key);
  }
}

function toggleDirection() {
  view.toggleSortOrder();
}

function toggleExpand(value: string) {
  if (expandedNodes.has(value)) {
    expandedNodes.delete(value);
  } else {
    expandedNodes.add(value);
  }
}
</script>

{#snippet TreeNode(item: BucketTreeNode, idPrefix: string, depth: number)}
  {let hasChildren = $derived(Boolean(item.children && item.children.length > 0))}
  {let isExpanded = $derived(expandedNodes.has(item.value))}
  {let activeGroup = $derived(view.activeSidebarGroup)}
  {let currentBucketValue = $derived(
    Boolean(activeGroup) && view.activeBucket.group === activeGroup ? view.activeBucket.value : null
  )}
  {let isActive = $derived(currentBucketValue !== null && currentBucketValue === item.value)}

  <div class="v-tree-node">
    <div class={["v-tree-row", { active: isActive }]} style:padding-left="{depth * 8}px">
      <button
        type="button"
        id="sidebar-item-{idPrefix}"
        class={["v-sidebar-item", { active: isActive }]}
        onclick={() => view.applyBucket(item.value)}
      >
        <span class="v-truncate label" title={item.label}>{item.label}</span>
        {#if item.sublabel}
          <span class="sublabel">{item.sublabel}</span>
        {/if}
      </button>

      {#if hasChildren}
        <button
          type="button"
          class={["v-tree-toggle", { active: isActive }]}
          onclick={() => toggleExpand(item.value)}
          title={isExpanded ? "Collapse" : "Expand"}
        >
          <span class="icon tree-icon">{isExpanded ? "arrow_drop_up" : "arrow_drop_down"}</span>
        </button>
      {/if}
    </div>

    {#if hasChildren && isExpanded}
      <div class="v-tree-children">
        {#each item.children as child, childIdx (child.value || child.label || childIdx)}
          {@render TreeNode(child, `${idPrefix}-${childIdx}`, depth + 1)}
        {/each}
      </div>
    {/if}
  </div>
{/snippet}

<div class="v-sidebar-container">
  <div class="v-sidebar-controls">
    <div class="v-control-row">
      <button
        type="button"
        class="v-btn-icon v-sidebar-button"
        onclick={toggleSubView}
        title={isCabinetsMode ? "Cabinets" : "Libraries"}
      >
        <span class="icon">{isCabinetsMode ? "shelves" : "auto_stories"}</span>
      </button>

      {#if isCabinetsMode}
        {#if cabinets.length > 0}
          <div class="v-button-wrapper v-flex-grow">
            <button
              type="button"
              class={["v-btn-icon v-sidebar-button v-btn-menu", { active: isCabinetMenuOpen }]}
              popovertarget="cabinet-menu"
              title="Cabinet"
            >
              <span class="v-truncate btn-label iconless">{cabinetLabel}</span>
              <span class="icon end-icon"
                >{isCabinetMenuOpen ? "arrow_drop_up" : "arrow_drop_down"}</span
              >
            </button>

            <div
              id="cabinet-menu"
              class="v-menu"
              popover="auto"
              ontoggle={(e) => {
                isCabinetMenuOpen = e.newState === "open";
              }}
            >
              {#each cabinets as entry (presetKey(entry.ref))}
                <button
                  type="button"
                  class={[
                    "v-menu-item",
                    {
                      selected:
                        view.activeCabinet !== null &&
                        presetKey(view.activeCabinet) === presetKey(entry.ref)
                    }
                  ]}
                  onclick={() => selectCabinet(entry.ref)}
                >
                  {entry.label}
                </button>
              {/each}
            </div>
          </div>
        {/if}
      {:else}
        <div class="v-button-wrapper v-flex-grow">
          <button
            type="button"
            class={["v-btn-icon v-sidebar-button v-btn-menu", { active: isPresetMenuOpen }]}
            popovertarget="preset-menu"
            title="Library"
          >
            <span class="v-truncate btn-label iconless">{presetLabel}</span>
            <span class="icon end-icon"
              >{isPresetMenuOpen ? "arrow_drop_up" : "arrow_drop_down"}</span
            >
          </button>

          <div
            id="preset-menu"
            class="v-menu"
            popover="auto"
            ontoggle={(e) => {
              isPresetMenuOpen = e.newState === "open";
            }}
          >
            {#each libraries as entry (presetKey(entry.ref))}
              <button
                type="button"
                class={[
                  "v-menu-item",
                  {
                    selected:
                      view.activePreset !== null &&
                      presetKey(view.activePreset) === presetKey(entry.ref)
                  }
                ]}
                onclick={() => selectLibrary(entry.ref)}
              >
                {entry.label}
              </button>
            {/each}
          </div>
        </div>
      {/if}
    </div>

    {#if filterItems.length > 0}
      <div class="v-control-row">
        <div class="v-button-wrapper v-flex-grow">
          <button
            type="button"
            class={["v-btn-icon v-sidebar-button v-btn-menu", { active: isFilterMenuOpen }]}
            popovertarget="filter-menu"
            title="Filter"
          >
            <span class="icon start-icon">texture</span>
            <span class="v-truncate btn-label">{filterLabel}</span>
            <span class="icon end-icon"
              >{isFilterMenuOpen ? "arrow_drop_up" : "arrow_drop_down"}</span
            >
          </button>

          <div
            id="filter-menu"
            class="v-menu"
            popover="auto"
            ontoggle={(e) => {
              isFilterMenuOpen = e.newState === "open";
            }}
          >
            {#each filterItems as { key, label } (key)}
              <button
                type="button"
                class={["v-menu-item", { selected: view.activeFilter === key }]}
                onclick={() => selectFilter(key)}
              >
                {label}
              </button>
            {/each}
          </div>
        </div>
      </div>
    {/if}

    {#if groupItems.length > 0}
      <div class="v-control-row">
        <div class="v-button-wrapper v-flex-grow">
          <button
            type="button"
            class={["v-btn-icon v-sidebar-button v-btn-menu", { active: isGroupMenuOpen }]}
            popovertarget="group-menu"
            title="Group By"
          >
            <span class="icon start-icon">stack_group</span>
            <span class="v-truncate btn-label">{groupLabel}</span>
            <span class="icon end-icon"
              >{isGroupMenuOpen ? "arrow_drop_up" : "arrow_drop_down"}</span
            >
          </button>

          <div
            id="group-menu"
            class="v-menu"
            popover="auto"
            ontoggle={(e) => {
              isGroupMenuOpen = e.newState === "open";
            }}
          >
            {#each groupItems as { key, label } (key)}
              <button
                type="button"
                class={["v-menu-item", { selected: view.activeSidebarGroup === key }]}
                onclick={() => selectGroup(key)}
              >
                {label}
              </button>
            {/each}
          </div>
        </div>
      </div>
    {/if}

    {#if orderItems.length > 0}
      <div class="v-control-row">
        <div class="v-button-wrapper v-flex-grow">
          <button
            type="button"
            class={["v-btn-icon v-sidebar-button v-btn-menu", { active: isSortMenuOpen }]}
            popovertarget="sort-menu"
            title="Sort By"
          >
            <span class="icon start-icon">swap_vert</span>
            <span class="v-truncate btn-label">{sortLabel}</span>
            <span class="icon end-icon">{isSortMenuOpen ? "arrow_drop_up" : "arrow_drop_down"}</span
            >
          </button>

          <div
            id="sort-menu"
            class="v-menu"
            popover="auto"
            ontoggle={(e) => {
              isSortMenuOpen = e.newState === "open";
            }}
          >
            {#if isCabinetsMode}
              <button
                type="button"
                class={["v-menu-item", { selected: view.activeOrder === null }]}
                onclick={() => selectCabinetOrder(null)}
              >
                Original
              </button>
            {/if}
            {#each orderItems as { key, label } (key)}
              <button
                type="button"
                class={["v-menu-item", { selected: view.activeOrder === key }]}
                onclick={() => selectOrderItem(key)}
              >
                {label}
              </button>
            {/each}
          </div>
        </div>

        <button
          type="button"
          class="v-btn-icon v-sidebar-button"
          onclick={toggleDirection}
          title={isReverse ? "Reverse Order" : "Default Order"}
        >
          <span class={["icon order-arrow", { mirrored: isReverse }]}>arrow_shape_up_stack</span>
        </button>
      </div>
    {/if}
  </div>

  <div class="v-sidebar-body">
    <div class="v-sidebar-scroll">
      {#if isCabinetsMode}
        {#each shelves as shelf (presetKey(shelf.ref))}
          <button
            type="button"
            class={[
              "v-sidebar-item",
              {
                active:
                  view.activePreset !== null &&
                  presetKey(view.activePreset) === presetKey(shelf.ref)
              }
            ]}
            onclick={() => selectShelf(shelf.ref)}
          >
            <span class="v-truncate label" title={shelf.label}>{shelf.label}</span>
          </button>
        {/each}
      {:else}
        {#each items as item, i (item.value || item.label || i)}
          {@render TreeNode(item, String(i), 0)}
        {/each}
      {/if}
    </div>
  </div>
</div>

<style>
.order-arrow {
  font-size: 22px;
}

.order-arrow.mirrored {
  transform: scaleY(-1);
}
</style>
