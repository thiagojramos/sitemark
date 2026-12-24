<script lang="ts">
  import { onMount } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
  import { api, errorText, type Adjust, type Attempt, type CandidateInfo, type Preview, type SiteSuggestion } from "../lib/api";
  import { app } from "../lib/store.svelte";

  let query = $state("");
  let stem = $state("");
  let manualStem = $state(false);
  let busy = $state(false);
  let phase = $state<"idle" | "search" | "fetch">("idle");
  let status = $state("Digite o nome de um site ou cole um link.");
  let statusKind = $state<"info" | "success" | "error" | "warn">("info");
  let progress = $state(0);
  let suggestions = $state<SiteSuggestion[]>([]);
  let sugPreview = $state<Record<string, string | null>>({});
  let candidates = $state<CandidateInfo[]>([]);
  let selected = $state<number | null>(null);
  let attempts = $state<Attempt[]>([]);
  let preview = $state<Preview | null>(null);
  let site = $state("");
  let lastPath = $state<string | null>(null);
  let existing = $state<string | null>(null);
  let adjust = $state<Adjust>({ trim: false, background: null, radius: 0, padding: 0 });
  let job = "";
  let gen = 0;
  let typedName = "";
  let previewTimer: ReturnType<typeof setTimeout> | undefined;

  const chosen = $derived(candidates.find((c) => c.id === selected) ?? null);

  onMount(() => {
    if (app.settings) adjust = { ...app.settings.adjust };
    const save = () => saveSelected(false);
    const cancel = () => cancelJob();
    window.addEventListener("fg-save", save);
    window.addEventListener("fg-cancel", cancel);
    queueMicrotask(() => document.getElementById("url-input")?.focus());
    return () => {
      window.removeEventListener("fg-save", save);
      window.removeEventListener("fg-cancel", cancel);
    };
  });

  $effect(() => {
    const pending = app.pendingSearch;
    if (!pending) return;
    query = pending;
    app.pendingSearch = null;
    manualStem = false;
    void start();
  });

  $effect(() => {
    const id = selected;
    const adj = $state.snapshot(adjust);
    if (id == null) {
      preview = null;
      return;
    }
    clearTimeout(previewTimer);
    previewTimer = setTimeout(() => {
      api.preview(id, adj).then((p) => {
        if (selected === id) preview = p;
      }).catch((e) => app.toast("error", errorText(e)));
    }, 80);
  });

  $effect(() => {
    const s = stem.trim();
    if (!s) {
      existing = null;
      return;
    }
    api.existingFile(s).then((name) => {
      if (stem.trim() === s) existing = name;
    }).catch(() => {});
  });

  async function onQuery() {
    if (manualStem) return;
    stem = query.trim() ? await api.suggestedStem(query) : "";
  }

  function setStatus(text: string, kind: typeof statusKind = "info") {
    status = text;
    statusKind = kind;
  }

  async function cancelJob() {
    if (!job) return;
    await api.cancelJob(job);
    busy = false;
    phase = "idle";
    setStatus("Cancelado.", "warn");
  }

  async function pasteAndFetch() {
    const text = (await readText()).trim();
    if (!text) {
      setStatus("A área de transferência está vazia.", "error");
      return;
    }
    query = text;
    manualStem = false;
    await start();
  }

  async function start() {
    const text = query.trim();
    if (!text) {
      setStatus("Digite um nome de site ou cole um link.", "error");
      return;
    }
    const my = ++gen;
    if (job) await api.cancelJob(job);
    suggestions = [];
    candidates = [];
    attempts = [];
    selected = null;
    preview = null;
    lastPath = null;
    progress = 4;
    busy = true;
    manualStem = false;
    stem = await api.suggestedStem(text);
    const isUrl = await api.isUrl(text);
    typedName = isUrl ? "" : text;
    if (!isUrl) {
      phase = "search";
      job = `search-${my}`;
      setStatus(`Procurando sites para “${text}”…`);
      try {
        const found = await api.searchSites(job, text);
        if (my !== gen) return;
        suggestions = found;
        sugPreview = {};
        busy = false;
        phase = "idle";
        if (!found.length) setStatus(`Nenhum site encontrado para “${text}”. Tente o domínio completo.`, "error");
        else setStatus(`${found.length} sugestão(ões). Confira a prévia e escolha o site para baixar.`);
        for (const s of found) {
          api.sitePreview(s.domain).then((thumb) => {
            if (suggestions.some((x) => x.domain === s.domain)) sugPreview = { ...sugPreview, [s.domain]: thumb };
          }).catch(() => {
            sugPreview = { ...sugPreview, [s.domain]: null };
          });
        }
      } catch (e) {
        if (my !== gen) return;
        busy = false;
        phase = "idle";
        setStatus(errorText(e), errorText(e).includes("cancel") ? "warn" : "error");
      }
      return;
    }
    await fetchUrl(text, my);
  }

  async function choose(s: SiteSuggestion) {
    suggestions = [];
    query = s.url;
    manualStem = false;
    stem = typedName || s.siteName;
    await fetchUrl(s.url, ++gen);
  }

  async function fetchUrl(url: string, my: number) {
    phase = "fetch";
    busy = true;
    job = `fetch-${my}`;
    site = url;
    setStatus("Consultando o site e as fontes em paralelo…");
    try {
      const summary = await api.fetchIcons(job, url, (ev) => {
        if (my !== gen) return;
        if (ev.type === "site") {
          if (!manualStem) stem = typedName || ev.siteName;
        } else if (ev.type === "progress") {
          progress = ev.total ? Math.round((ev.done / ev.total) * 100) : 10;
          setStatus(ev.message);
        } else if (ev.type === "candidate") {
          const next = candidates.filter((c) => c.id !== ev.candidate.replaces && c.id !== ev.candidate.id);
          candidates = [...next, ev.candidate].sort((a, b) => b.score - a.score);
          if (selected == null || selected === ev.candidate.replaces) selected = candidates[0]?.id ?? ev.candidate.id;
        } else if (ev.type === "removed") {
          candidates = candidates.filter((c) => c.id !== ev.id);
        } else if (ev.type === "attempt") {
          attempts = [...attempts, ev.attempt];
        }
      });
      if (my !== gen) return;
      busy = false;
      phase = "idle";
      progress = 100;
      candidates = summary.candidates;
      if (summary.cancelled) {
        setStatus("Busca cancelada.", "warn");
        return;
      }
      if (!summary.candidates.length) {
        selected = null;
        setStatus("Não foi possível baixar nenhum favicon deste endereço.", "error");
        return;
      }
      selected = summary.candidates[0].id;
      if (!manualStem) stem = typedName || summary.siteName;
      setStatus(`${summary.candidates.length} ícone(s) em ${(summary.elapsedMs / 1000).toFixed(1)} s.`);
      if (app.settings?.autoSave) await saveSelected(true);
    } catch (e) {
      if (my !== gen) return;
      busy = false;
      phase = "idle";
      setStatus(errorText(e), "error");
    }
  }

  async function saveSelected(auto: boolean, policy: import("../lib/api").ConflictPolicy | null = null) {
    if (selected == null || !chosen) return;
    try {
      const out = await api.saveIcon({
        candidateId: selected,
        stem: stem || chosen.format,
        adjust: $state.snapshot(adjust),
        policy,
        auto,
        site,
      });
      if (out.status === "saved") {
        lastPath = out.path;
        app.historyVersion++;
        const extra = out.replaced ? " (anterior salvo em Originais)" : "";
        setStatus(`${auto ? "Salvo automaticamente" : "Salvo"}: ${out.fileName}${extra}`, "success");
        app.toast("success", `${out.fileName} salvo`, { label: "Mostrar", run: () => api.revealPath(out.path) });
      } else if (out.status === "conflict") {
        setStatus(`Já existe ${out.fileName}. Escolha o que fazer.`, "warn");
        app.toast("warn", `Já existe ${out.fileName}`, {
          label: "Substituir",
          run: () => saveSelected(false, "backupReplace"),
        });
      } else {
        setStatus(`Pulado: ${out.fileName} já existe.`, "warn");
      }
    } catch (e) {
      setStatus(errorText(e), "error");
    }
  }

  async function chooseDir() {
    const dir = await open({ directory: true, defaultPath: app.settings?.outputDir });
    if (typeof dir === "string") app.update({ outputDir: dir });
  }

  onMount(() => {
    const pick = () => chooseDir();
    window.addEventListener("fg-choose-dir", pick);
    return () => window.removeEventListener("fg-choose-dir", pick);
  });
</script>

<h1 class="page-title">Buscar favicon</h1>
<p class="page-sub">Nome do site ou qualquer link. As fontes são consultadas ao mesmo tempo e os ícones aparecem enquanto chegam.</p>

<section class="card">
  <label class="label" for="url-input">Link ou nome</label>
  <div class="row">
    <input id="url-input" type="text" class="grow" bind:value={query} oninput={onQuery} onkeydown={(e) => e.key === "Enter" && start()} placeholder="Perplexity ou https://site.com" />
    <button class="ghost" onclick={pasteAndFetch}>Colar</button>
    <button class="primary" onclick={start} disabled={busy}>Buscar</button>
    {#if busy}<button class="ghost" onclick={cancelJob}>Cancelar</button>{/if}
  </div>

  <div class="row" style="margin-top:0.75rem">
    <div class="grow">
      <label class="label" for="stem">Nome do arquivo</label>
      <input id="stem" type="text" bind:value={stem} oninput={() => (manualStem = true)} placeholder="site.ico" />
    </div>
    <div class="grow">
      <span class="label">Pasta</span>
      <div class="row">
        <input type="text" readonly value={app.settings?.outputDir ?? ""} aria-label="Pasta de destino" />
        <button class="ghost" onclick={chooseDir}>Alterar</button>
        <button class="ghost" onclick={() => app.settings && api.openDir(app.settings.outputDir)}>Abrir</button>
      </div>
    </div>
  </div>
  <label class="check" style="margin-top:0.7rem">
    <input type="checkbox" checked={app.settings?.autoSave ?? true} onchange={(e) => app.update({ autoSave: (e.currentTarget as HTMLInputElement).checked })} />
    Salvar automaticamente o melhor ícone
  </label>
  {#if existing}
    <p class="muted small">Já existe <strong>{existing}</strong> nesta pasta. Política atual: {app.settings?.conflictPolicy === "backupReplace" ? "backup em Originais e substituir" : app.settings?.conflictPolicy === "ask" ? "perguntar" : "salvar com sufixo"}.</p>
  {/if}
  {#if busy || progress > 0}
    <div class="progress" style="margin-top:0.6rem" aria-hidden="true"><span style="width:{progress}%"></span></div>
  {/if}
</section>

<p class="banner {statusKind === "info" ? "" : statusKind}" role="status">{status}</p>

{#if suggestions.length}
  <section class="card sug" style="margin-bottom:0.8rem">
    <div class="row"><strong class="grow">Prévia dos sites — clique para baixar</strong><button class="ghost" onclick={() => (suggestions = [])}>Fechar</button></div>
    {#each suggestions as s}
      <button onclick={() => choose(s)}>
        {#if sugPreview[s.domain]}
          <img src={sugPreview[s.domain]} alt="" />
        {:else}
          <span class="ph" aria-hidden="true"></span>
        {/if}
        <span>{s.title}<span class="muted"> — {s.domain}</span></span>
      </button>
    {/each}
  </section>
{/if}

{#if chosen}
  <section class="card">
    <div class="row" style="align-items:flex-start; gap:1rem; flex-wrap:wrap">
      <div>
        <div class="previews">
          <div>
            <div class="board">{#if preview}<img src={preview.large} alt="Prévia em fundo claro" />{/if}</div>
            <p class="muted small" style="text-align:center">Fundo claro</p>
          </div>
          <div>
            <div class="board dark">{#if preview}<img src={preview.large} alt="Prévia em fundo escuro" />{/if}</div>
            <p class="muted small" style="text-align:center">Fundo escuro</p>
          </div>
        </div>
        <div class="sizes" aria-label="Tamanhos reais">
          {#each preview?.sizes ?? [] as s}
            <div class="size-cell light"><img src={s.url} width={s.size} height={s.size} alt="{s.size} px em fundo claro" /><span class="small">{s.size}</span></div>
            <div class="size-cell dark"><img src={s.url} width={s.size} height={s.size} alt="{s.size} px em fundo escuro" /></div>
          {/each}
        </div>
      </div>
      <div class="grow">
        <strong>{chosen.format} · {chosen.width}×{chosen.height}</strong>
        <p class="muted small">{chosen.origin} · pontuação {chosen.score}</p>
        <p class="small" style="word-break:break-all">{chosen.url}</p>
        {#if chosen.frames.length}
          <p class="small">Quadros nativos: {chosen.frames.join(", ")} px</p>
        {/if}
        <div class="row" style="flex-wrap:wrap">
          <button class="primary" onclick={() => saveSelected(false)}>Salvar .ico</button>
          <button class="ghost" disabled={!lastPath} onclick={() => lastPath && api.revealPath(lastPath)}>Mostrar</button>
          <button class="ghost" disabled={!lastPath} onclick={() => lastPath && writeText(lastPath).then(() => app.toast("info", "Caminho copiado"))}>Copiar caminho</button>
        </div>
        <fieldset style="margin-top:0.8rem; border:1px solid var(--border); border-radius:12px; padding:0.7rem">
          <legend class="label">Ajustes</legend>
          <label class="check"><input type="checkbox" bind:checked={adjust.trim} /> Recortar margem transparente</label>
          <label class="check"><input type="checkbox" checked={!!adjust.background} onchange={(e) => (adjust.background = (e.currentTarget as HTMLInputElement).checked ? adjust.background ?? "#ffffff" : null)} /> Fundo sólido
            {#if adjust.background}<input type="color" bind:value={adjust.background} aria-label="Cor de fundo" />{/if}
          </label>
          <label class="label" for="radius">Cantos ({adjust.radius}%)</label>
          <input id="radius" type="range" min="0" max="50" bind:value={adjust.radius} />
          <label class="label" for="pad">Margem interna ({adjust.padding}%)</label>
          <input id="pad" type="range" min="0" max="30" bind:value={adjust.padding} />
        </fieldset>
      </div>
    </div>

    <p class="label" style="margin-top:0.9rem">Outras versões</p>
    <div class="grid">
      {#each candidates as c (c.id)}
        <button class="cand" aria-pressed={c.id === selected} onclick={() => (selected = c.id)} title={c.url}>
          <img src={c.thumb} alt="" />
          <small>{c.format} · {c.format === "SVG" ? "vetor" : `${c.width}px`}</small>
          <small>{c.origin}</small>
        </button>
      {/each}
    </div>

    <details style="margin-top:0.8rem">
      <summary>Detalhes das tentativas ({attempts.length})</summary>
      <table>
        <thead><tr><th>Fonte</th><th>URL</th><th>Resultado</th><th>ms</th></tr></thead>
        <tbody>
          {#each attempts as a}
            <tr>
              <td>{a.origin}</td>
              <td style="word-break:break-all">{a.url}</td>
              <td class={a.ok ? "ok" : "bad"}>{a.detail}</td>
              <td>{a.ms}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </details>
  </section>
{/if}
