<script lang="ts">
  import { save } from "@tauri-apps/plugin-dialog";
  import { api, errorText, type BatchEvent, type BatchStatus, type SiteSuggestion } from "../lib/api";
  import { app } from "../lib/store.svelte";

  type Row = BatchEvent & { input: string };

  let text = $state("");
  let rows = $state<Row[]>([]);
  let running = $state(false);
  let job = "";
  let sugPreview = $state<Record<string, string | null>>({});

  const STATUS: Record<BatchStatus | "queued", string> = {
    queued: "Na fila",
    searching: "Procurando",
    fetching: "Baixando",
    saved: "Salvo",
    skipped: "Pulado",
    failed: "Falhou",
    needsChoice: "Escolher site",
    cancelled: "Cancelado",
  };

  function lines(): string[] {
    return text.split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
  }

  async function run(items?: { index: number; input: string; url: string | null }[]) {
    const inputs = lines();
    const batch = items ?? inputs.map((input, index) => ({ index, input, url: null }));
    if (!batch.length) return;
    if (!items) {
      rows = inputs.map((input, index) => ({
        index, input, status: "searching", message: "Na fila", fileName: null, path: null, thumb: null, suggestions: [],
      }));
    }
    running = true;
    job = `batch-${Date.now()}`;
    try {
      await api.batchStart(job, batch, (ev) => {
        rows = rows.map((r) => (r.index === ev.index ? { ...r, ...ev } : r));
        if (ev.status === "needsChoice") {
          for (const s of ev.suggestions) {
            if (s.domain in sugPreview) continue;
            api.sitePreview(s.domain).then((thumb) => {
              sugPreview = { ...sugPreview, [s.domain]: thumb };
            }).catch(() => {
              sugPreview = { ...sugPreview, [s.domain]: null };
            });
          }
        }
        if (ev.status === "saved") app.historyVersion++;
      });
    } catch (e) {
      app.toast("error", errorText(e));
    } finally {
      running = false;
    }
  }

  async function cancel() {
    if (job) await api.cancelJob(job);
  }

  async function choose(row: Row, s: SiteSuggestion) {
    rows = rows.map((r) => (r.index === row.index ? { ...r, status: "fetching", message: `Baixando ${s.domain}…`, suggestions: [] } : r));
    await run([{ index: row.index, input: row.input, url: s.url }]);
  }

  async function retryFailed() {
    const failed = rows.filter((r) => r.status === "failed" || r.status === "cancelled" || r.status === "skipped");
    if (!failed.length) return;
    await run(failed.map((r) => ({ index: r.index, input: r.input, url: null })));
  }

  async function exportReport() {
    const path = await save({ defaultPath: "relatorio-favicons.txt", filters: [{ name: "Texto", extensions: ["txt"] }] });
    if (!path) return;
    const body = rows.map((r) => `${r.input}\t${STATUS[r.status]}\t${r.fileName ?? ""}\t${r.message}`).join("\n");
    await api.writeText(path, body);
    app.toast("success", "Relatório salvo");
  }

  const done = $derived(rows.filter((r) => ["saved", "skipped", "failed", "cancelled", "needsChoice"].includes(r.status)).length);
</script>

<h1 class="page-title">Lote</h1>
<p class="page-sub">Um link ou nome por linha. Até {app.settings?.batchParallel ?? 6} sites são processados ao mesmo tempo.</p>

<section class="card">
  <label class="label" for="batch-text">Links ou nomes</label>
  <textarea id="batch-text" bind:value={text} placeholder={"github.com\nPerplexity\nhttps://linear.app"}></textarea>
  <div class="row" style="margin-top:0.7rem; flex-wrap:wrap">
    <button class="primary" onclick={() => run()} disabled={running || !lines().length}>Baixar todos</button>
    {#if running}<button class="ghost" onclick={cancel}>Cancelar</button>{/if}
    <button class="ghost" onclick={retryFailed} disabled={running || !rows.some((r) => ["failed", "cancelled", "skipped"].includes(r.status))}>Repetir falhas</button>
    <button class="ghost" onclick={exportReport} disabled={!rows.length}>Exportar relatório</button>
    {#if rows.length}<span class="muted small">{done}/{rows.length}</span>{/if}
  </div>
</section>

{#if rows.length}
  <section class="card" style="margin-top:0.8rem">
    <table>
      <thead><tr><th></th><th>Entrada</th><th>Status</th><th>Arquivo</th><th></th></tr></thead>
      <tbody>
        {#each rows as row (row.index)}
          <tr>
            <td>{#if row.thumb}<img src={row.thumb} alt="" width="28" height="28" />{/if}</td>
            <td>{row.input}</td>
            <td class={row.status === "saved" ? "ok" : row.status === "failed" ? "bad" : ""}>{STATUS[row.status]}<div class="muted small">{row.message}</div>
              {#if row.status === "needsChoice"}
                <div class="sug" style="margin-top:0.35rem">
                  {#each row.suggestions as s}
                    <button onclick={() => choose(row, s)}>
                      {#if sugPreview[s.domain]}<img src={sugPreview[s.domain]} alt="" width="28" height="28" />{/if}
                      {s.title} — {s.domain}
                    </button>
                  {/each}
                </div>
              {/if}
            </td>
            <td>{row.fileName ?? ""}</td>
            <td>{#if row.path}<button class="ghost" onclick={() => api.revealPath(row.path!)}>Mostrar</button>{/if}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </section>
{/if}
