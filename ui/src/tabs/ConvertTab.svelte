<script lang="ts">
  import { onMount } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import { api, errorText, type ConvertResult, type FolderReport } from "../lib/api";
  import { app } from "../lib/store.svelte";

  let results = $state<ConvertResult[]>([]);
  let report = $state<FolderReport | null>(null);
  let busy = $state(false);
  let over = $state(false);

  const OK_EXT = ["svg", "png", "webp", "ico", "jpg", "jpeg", "gif", "bmp"];

  onMount(() => {
    const pending = app.pendingFiles;
    if (pending?.length) {
      app.pendingFiles = null;
      void convertFiles(pending);
    }
  });

  $effect(() => {
    const pending = app.pendingFiles;
    if (!pending?.length || app.tab !== "convert") return;
    app.pendingFiles = null;
    void convertFiles(pending);
  });

  async function convertFiles(files: File[]) {
    busy = true;
    const next: ConvertResult[] = [];
    for (const file of files) {
      const ext = file.name.split(".").pop()?.toLowerCase() ?? "";
      if (!OK_EXT.includes(ext)) {
        next.push({ name: file.name, outcome: null, error: "Formato não suportado", thumb: null, format: null, size: null });
        continue;
      }
      try {
        const bytes = new Uint8Array(await file.arrayBuffer());
        next.push(await api.convertFile(file.name, bytes, null));
      } catch (e) {
        next.push({ name: file.name, outcome: null, error: errorText(e), thumb: null, format: null, size: null });
      }
    }
    results = [...next, ...results];
    app.historyVersion++;
    busy = false;
  }

  async function pickFiles() {
    const picked = await open({ multiple: true, filters: [{ name: "Imagens", extensions: OK_EXT }] });
    const paths = Array.isArray(picked) ? picked : typeof picked === "string" ? [picked] : [];
    if (!paths.length) return;
    busy = true;
    try {
      const converted = await api.convertPaths(paths, null);
      results = [...converted, ...results];
      app.historyVersion++;
    } catch (e) {
      app.toast("error", errorText(e));
    } finally {
      busy = false;
    }
  }

  async function processFolder() {
    const dir = await open({ directory: true, defaultPath: app.settings?.outputDir });
    if (typeof dir !== "string") return;
    busy = true;
    try {
      report = await api.processFolder(dir);
      app.toast("success", `Pasta processada: ${report.converted} convertidos, ${report.normalized} corrigidos`);
    } catch (e) {
      app.toast("error", errorText(e));
    } finally {
      busy = false;
    }
  }

  function onDrop(e: DragEvent) {
    e.preventDefault();
    over = false;
    const files = e.dataTransfer ? Array.from(e.dataTransfer.files) : [];
    if (files.length) void convertFiles(files);
  }
</script>

<h1 class="page-title">Converter arquivos</h1>
<p class="page-sub">Arraste .svg, .png, .webp, .ico, .jpg ou .gif. O resultado é o mesmo ICO 16–256 px do restante do app. “Processar pasta” faz o trabalho do antigo Converter_para_ICO.</p>

<section
  class={["card", "drop", over && "active"]}
  role="button"
  tabindex="0"
  ondragover={(e) => { e.preventDefault(); over = true; }}
  ondragleave={() => (over = false)}
  ondrop={onDrop}
>
  Solte os arquivos aqui
  <div class="row" style="justify-content:center; margin-top:0.8rem">
    <button class="primary" onclick={pickFiles} disabled={busy}>Escolher arquivos</button>
    <button class="ghost" onclick={processFolder} disabled={busy}>Processar pasta</button>
  </div>
</section>

{#if report}
  <section class="card" style="margin-top:0.8rem">
    <p>Convertidos: {report.converted} · Corrigidos: {report.normalized} · Já estavam ok: {report.alreadyOk} · Originais movidos: {report.moved} · Erros: {report.errors.length}</p>
    <pre class="small" style="white-space:pre-wrap">{report.log.join("\n")}</pre>
  </section>
{/if}

{#if results.length}
  <section class="card" style="margin-top:0.8rem">
    <table>
      <thead><tr><th></th><th>Arquivo</th><th>Resultado</th></tr></thead>
      <tbody>
        {#each results as r, i (r.name + i)}
          <tr>
            <td>{#if r.thumb}<img src={r.thumb} alt="" width="28" height="28" />{/if}</td>
            <td>{r.name}<div class="muted small">{r.format ?? ""} {r.size ?? ""}</div></td>
            <td class={r.error || r.outcome?.status !== "saved" ? "bad" : "ok"}>
              {#if r.error}{r.error}
              {:else if r.outcome?.status === "saved"}Salvo como {r.outcome.fileName}
              {:else if r.outcome?.status === "conflict"}Já existe {r.outcome.fileName}
              {:else if r.outcome?.status === "skipped"}Pulado: {r.outcome.fileName}
              {/if}
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  </section>
{/if}
