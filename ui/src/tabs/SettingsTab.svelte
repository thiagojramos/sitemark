<script lang="ts">
  import { open } from "@tauri-apps/plugin-dialog";
  import { api, type ConflictPolicy, type ThemeChoice } from "../lib/api";
  import { app, THEME_LABEL } from "../lib/store.svelte";

  const s = $derived(app.settings);

  async function chooseDir() {
    if (!s) return;
    const dir = await open({ directory: true, defaultPath: s.outputDir });
    if (typeof dir === "string") app.update({ outputDir: dir });
  }
</script>

<h1 class="page-title">Configurações</h1>
<p class="page-sub">As mudanças são salvas automaticamente em %APPDATA%\FaviconGrabber.</p>

{#if s}
  <section class="card settings-grid">
    <div>
      <span class="label">Pasta de destino</span>
      <div class="row">
        <input type="text" readonly value={s.outputDir} />
        <button class="ghost" onclick={chooseDir}>Alterar</button>
        <button class="ghost" onclick={() => api.openDir(s.outputDir)}>Abrir</button>
      </div>
    </div>

    <fieldset style="border:1px solid var(--border); border-radius:12px; padding:0.7rem">
      <legend class="label">Se o arquivo .ico já existir</legend>
      <label class="check"><input type="radio" name="policy" checked={s.conflictPolicy === "backupReplace"} onchange={() => app.update({ conflictPolicy: "backupReplace" as ConflictPolicy })} /> Guardar o antigo em Originais e substituir (padrão)</label>
      <label class="check"><input type="radio" name="policy" checked={s.conflictPolicy === "ask"} onchange={() => app.update({ conflictPolicy: "ask" as ConflictPolicy })} /> Perguntar (no salvamento automático e no lote, pular e avisar)</label>
      <label class="check"><input type="radio" name="policy" checked={s.conflictPolicy === "suffix"} onchange={() => app.update({ conflictPolicy: "suffix" as ConflictPolicy })} /> Nunca substituir: salvar como Nome_2.ico</label>
    </fieldset>

    <label class="check"><input type="checkbox" checked={s.autoSave} onchange={(e) => app.update({ autoSave: (e.currentTarget as HTMLInputElement).checked })} /> Salvar automaticamente o melhor ícone</label>
    <label class="check"><input type="checkbox" checked={s.useServices} onchange={(e) => app.update({ useServices: (e.currentTarget as HTMLInputElement).checked })} /> Usar serviços de fallback (Google, DuckDuckGo, icon.horse) quando o site bloqueia</label>

    <label class="label" for="conn">Conexões simultâneas: {s.maxConnections}</label>
    <input id="conn" type="range" min="4" max="48" value={s.maxConnections} onchange={(e) => app.update({ maxConnections: Number((e.currentTarget as HTMLInputElement).value) })} />

    <label class="label" for="par">Sites em paralelo no lote: {s.batchParallel}</label>
    <input id="par" type="range" min="1" max="12" value={s.batchParallel} onchange={(e) => app.update({ batchParallel: Number((e.currentTarget as HTMLInputElement).value) })} />

    <div>
      <label class="label" for="theme">Tema</label>
      <select id="theme" value={s.theme} onchange={(e) => app.update({ theme: (e.currentTarget as HTMLSelectElement).value as ThemeChoice })}>
        {#each Object.entries(THEME_LABEL) as [value, label]}
          <option {value}>{label}</option>
        {/each}
      </select>
    </div>

    <label class="label" for="font">Tamanho da fonte: {s.fontScale}%</label>
    <input id="font" type="range" min="80" max="160" step="5" value={s.fontScale} onchange={(e) => app.update({ fontScale: Number((e.currentTarget as HTMLInputElement).value) })} />

    <fieldset style="border:1px solid var(--border); border-radius:12px; padding:0.7rem">
      <legend class="label">Ajustes padrão ao salvar</legend>
      <label class="check"><input type="checkbox" checked={s.adjust.trim} onchange={(e) => app.update({ adjust: { ...s.adjust, trim: (e.currentTarget as HTMLInputElement).checked } })} /> Recortar margem transparente</label>
      <label class="label" for="dr">Cantos ({s.adjust.radius}%)</label>
      <input id="dr" type="range" min="0" max="50" value={s.adjust.radius} onchange={(e) => app.update({ adjust: { ...s.adjust, radius: Number((e.currentTarget as HTMLInputElement).value) } })} />
      <label class="label" for="dp">Margem interna ({s.adjust.padding}%)</label>
      <input id="dp" type="range" min="0" max="30" value={s.adjust.padding} onchange={(e) => app.update({ adjust: { ...s.adjust, padding: Number((e.currentTarget as HTMLInputElement).value) } })} />
    </fieldset>
  </section>
{/if}
