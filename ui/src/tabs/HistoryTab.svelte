<script lang="ts">
  import { api, errorText, type HistoryEntry } from "../lib/api";
  import { app, relativeTime } from "../lib/store.svelte";

  let items = $state<HistoryEntry[]>([]);

  $effect(() => {
    app.historyVersion;
    if (app.tab !== "history") return;
    api.historyList().then((list) => (items = list)).catch((e) => app.toast("error", errorText(e)));
  });

  async function remove(id: number) {
    items = await api.historyRemove(id);
  }

  async function clearAll() {
    items = await api.historyRemove(null);
  }
</script>

<h1 class="page-title">Histórico</h1>
<p class="page-sub">Últimos ícones salvos. Baixar de novo usa o site de origem.</p>

<div class="row" style="margin-bottom:0.7rem">
  <button class="ghost" onclick={clearAll} disabled={!items.length}>Limpar histórico</button>
  <span class="muted small">{items.length} item(ns)</span>
</div>

{#if !items.length}
  <p class="muted">Nada salvo ainda.</p>
{:else}
  <div class="history">
    {#each items as item (item.id)}
      <article>
        <img src={item.thumb} alt="" />
        <div class="grow">
          <strong>{item.fileName}</strong>
          <div class="muted small">{item.format} · {relativeTime(item.savedAt)}</div>
          <div class="row" style="margin-top:0.3rem; flex-wrap:wrap">
            {#if item.site && item.site !== "Arquivo local"}
              <button class="ghost" onclick={() => app.searchFor(item.site)}>Baixar de novo</button>
            {/if}
            <button class="ghost" onclick={() => api.revealPath(item.path).catch((e) => app.toast("error", errorText(e)))}>Mostrar</button>
            <button class="ghost" onclick={() => remove(item.id)}>Remover</button>
          </div>
        </div>
      </article>
    {/each}
  </div>
{/if}
