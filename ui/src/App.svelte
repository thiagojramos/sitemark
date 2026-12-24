<script lang="ts">
  import { onMount } from "svelte";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { readText } from "@tauri-apps/plugin-clipboard-manager";
  import { app, TABS, THEME_LABEL } from "./lib/store.svelte";
  import SearchTab from "./tabs/SearchTab.svelte";
  import BatchTab from "./tabs/BatchTab.svelte";
  import ConvertTab from "./tabs/ConvertTab.svelte";
  import HistoryTab from "./tabs/HistoryTab.svelte";
  import SettingsTab from "./tabs/SettingsTab.svelte";

  let ready = $state(false);

  onMount(async () => {
    await app.init();
    ready = true;
    await getCurrentWindow().show();
    await getCurrentWindow().setFocus();
  });

  function inField(target: EventTarget | null) {
    const el = target as HTMLElement | null;
    return !!el && (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.isContentEditable);
  }

  async function onKey(e: KeyboardEvent) {
    if (e.key === "Escape") {
      window.dispatchEvent(new CustomEvent("fg-cancel"));
      return;
    }
    if (!e.ctrlKey) return;
    const k = e.key.toLowerCase();
    if (k === "l") {
      e.preventDefault();
      app.tab = "search";
      queueMicrotask(() => (document.getElementById("url-input") as HTMLInputElement | null)?.select());
    } else if (k === "s") {
      e.preventDefault();
      window.dispatchEvent(new CustomEvent("fg-save"));
    } else if (k === "t") {
      e.preventDefault();
      app.cycleTheme();
    } else if (k === "o") {
      e.preventDefault();
      window.dispatchEvent(new CustomEvent("fg-choose-dir"));
    } else if (k === "v" && !inField(e.target)) {
      e.preventDefault();
      const text = (await readText()).trim();
      if (text) app.searchFor(text);
    } else if (k === "=" || k === "+") {
      e.preventDefault();
      app.changeFont(10);
    } else if (k === "-") {
      e.preventDefault();
      app.changeFont(-10);
    } else if (k >= "1" && k <= "5") {
      e.preventDefault();
      app.tab = TABS[Number(k) - 1].id;
    }
  }

  function droppedFiles(dt: DataTransfer | null): File[] {
    return dt ? Array.from(dt.files) : [];
  }

  function onDrop(e: DragEvent) {
    e.preventDefault();
    const files = droppedFiles(e.dataTransfer);
    if (files.length) {
      app.convertFiles(files);
      return;
    }
    const text = e.dataTransfer?.getData("text/uri-list") || e.dataTransfer?.getData("text/plain") || "";
    const first = text.split(/\r?\n/).find((l) => l && !l.startsWith("#"));
    if (first) app.searchFor(first.trim());
  }
</script>

<svelte:window onkeydown={onKey} ondragover={(e) => e.preventDefault()} ondrop={onDrop} />

{#if ready && app.settings}
  <div class="shell">
    <aside class="sidebar">
      <div class="brand">
        <img src="/icon.png" alt="" />
        <div>
          <strong>Favicon Grabber</strong>
          <span>v2 · Rust</span>
        </div>
      </div>
      <nav class="nav" aria-label="Seções">
        {#each TABS as tab}
          <button aria-current={app.tab === tab.id ? "page" : undefined} onclick={() => (app.tab = tab.id)}>
            {tab.label}
            <span class="muted small">Ctrl+{tab.key}</span>
          </button>
        {/each}
      </nav>
      <div class="side-foot">
        <button onclick={() => app.changeFont(-10)} aria-label="Diminuir fonte">A−</button>
        <button onclick={() => app.changeFont(10)} aria-label="Aumentar fonte">A+</button>
        <button onclick={() => app.cycleTheme()} title="Ctrl+T">{THEME_LABEL[app.settings.theme]}</button>
      </div>
    </aside>
    <main class="main">
      {#if app.tab === "search"}
        <SearchTab />
      {:else if app.tab === "batch"}
        <BatchTab />
      {:else if app.tab === "convert"}
        <ConvertTab />
      {:else if app.tab === "history"}
        <HistoryTab />
      {:else}
        <SettingsTab />
      {/if}
    </main>
  </div>
{/if}

<div class="toasts" aria-live="polite">
  {#each app.toasts as toast (toast.id)}
    <div class="toast {toast.kind}" role="status">
      <span class="grow">{toast.text}</span>
      {#if toast.action}
        <button class="ghost" onclick={() => toast.action?.run()}>{toast.action.label}</button>
      {/if}
      <button class="ghost" onclick={() => app.dismiss(toast.id)} aria-label="Fechar aviso">×</button>
    </div>
  {/each}
</div>
