<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { open as openDialog } from "@tauri-apps/plugin-dialog";
  import DiskLedger from "./lib/DiskLedger.svelte";
  import { baseName, formatBytes } from "./lib/format";
  import type {
    Capabilities,
    CollisionPolicy,
    ExtractMode,
    Plan,
    ProgressEvent,
    RecentItem,
    RestoreSummary,
    RunSummary,
    Screen,
    ThemeMode,
  } from "./lib/types";

  const isTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
  const isAndroid = typeof navigator !== "undefined" && /Android/i.test(navigator.userAgent);

  let screen = $state<Screen>("home");
  let archivePath = $state("");
  let outputDir = $state("");
  let mode = $state<ExtractMode>("InPlace");
  let collision = $state<CollisionPolicy>("Refuse");
  let verifyFirst = $state(false);
  let theme = $state<ThemeMode>("system");
  let keepFreeMarginMb = $state(0);

  let plan = $state<Plan | null>(null);
  let progress = $state<ProgressEvent | null>(null);
  let summary = $state<RunSummary | null>(null);
  let restoreSummary = $state<RestoreSummary | null>(null);
  let capabilities = $state<Capabilities | null>(null);
  let errorMsg = $state<string | null>(null);
  let logs = $state<string[]>([]);
  let recents = $state<RecentItem[]>([]);
  let dragActive = $state(false);
  let busy = $state(false);

  $effect(() => {
    if (typeof document !== "undefined") {
      document.documentElement.setAttribute("data-theme", theme);
    }
  });

  function pushLog(msg: string) {
    logs = [`${new Date().toLocaleTimeString()} ${msg}`, ...logs].slice(0, 60);
  }

  async function loadCapabilities() {
    if (!isTauri) {
      capabilities = {
        platform: "browser-preview",
        truncate_ok: true,
        free_space_ok: true,
        punch_hole_supported: false,
        available_bytes: 24 * 1024 * 1024 * 1024,
        details: "Browser preview mode (Tauri backend not attached)",
        version: "0.8.0",
      };
      return;
    }
    try {
      capabilities = await invoke<Capabilities>("capabilities");
    } catch (e) {
      pushLog(`capabilities error: ${String(e)}`);
    }
  }

  async function runPlan(targetArchive: string, targetOut?: string) {
    errorMsg = null;
    archivePath = targetArchive.trim();
    if (!archivePath) return;

    const resolvedOut =
      (targetOut ?? outputDir).trim() ||
      archivePath.replace(/[\\/][^\\/]+$/, "") ||
      ".";
    outputDir = resolvedOut;

    if (!isTauri) {
      plan = {
        format: "zip",
        fits: true,
        in_place_supported: true,
        mode,
        entry_count: 14,
        archive_bytes: 64 * 1024 * 1024,
        total_uncompressed_bytes: 128 * 1024 * 1024,
        peak_needed: 12 * 1024 * 1024,
        available: 4200 * 1024 * 1024,
        keep_free_margin: 210 * 1024 * 1024,
        largest_unit: 12 * 1024 * 1024,
        steps_count: 14,
        warnings: [],
        reason: null,
      };
      screen = "plan";
      return;
    }

    busy = true;
    try {
      plan = await invoke<Plan>("plan", {
        archivePath,
        outputDir,
        keepArchive: mode === "KeepArchive",
        keepFreeMarginBytes: keepFreeMarginMb > 0 ? keepFreeMarginMb * 1024 * 1024 : null,
      });
      screen = "plan";
    } catch (e) {
      errorMsg = String(e);
    } finally {
      busy = false;
    }
  }

  async function chooseArchive() {
    errorMsg = null;
    if (!isTauri) {
      await runPlan("demo-archive.zip", "./extracted");
      return;
    }
    try {
      const picked = isAndroid
        ? await invoke<string | null>("pick_extract_file")
        : await openDialog({
            multiple: false,
            directory: false,
            filters: [{ name: "Archives", extensions: ["zip"] }],
          });
      if (typeof picked === "string" && picked.trim()) {
        await runPlan(picked.trim());
      }
    } catch (e) {
      errorMsg = String(e);
    }
  }

  async function chooseOutputDir() {
    errorMsg = null;
    if (!isTauri) return;
    try {
      const picked = isAndroid
        ? await invoke<string | null>("pick_extract_folder")
        : await openDialog({ multiple: false, directory: true });
      if (typeof picked === "string" && picked.trim()) {
        outputDir = picked.trim();
        await runPlan(archivePath, outputDir);
      }
    } catch (e) {
      errorMsg = String(e);
    }
  }

  async function startExtraction() {
    if (!plan || !plan.fits) return;
    errorMsg = null;
    restoreSummary = null;
    summary = null;
    progress = {
      units_done: 0,
      units_total: plan.entry_count,
      archive_remaining_bytes: plan.archive_bytes,
      extracted_bytes: 0,
      total_uncompressed_bytes: plan.total_uncompressed_bytes,
      current_path: "",
      crossed_halfway: false,
    };
    screen = "running";

    if (!isTauri) {
      errorMsg = "Browser preview has no filesystem backend. Run the native Halfway app to extract.";
      screen = "plan";
      return;
    }

    busy = true;
    try {
      const res = await invoke<RunSummary>("start", {
        archivePath,
        outputDir,
        keepArchive: mode === "KeepArchive",
        collision,
        verifyFirst,
        keepFreeMarginBytes: keepFreeMarginMb > 0 ? keepFreeMarginMb * 1024 * 1024 : null,
      });
      summary = res;
      recents = [
        {
          archivePath,
          outputDir,
          status: res.paused ? ("paused" as const) : ("done" as const),
          timestamp: Date.now(),
        },
        ...recents.filter((r) => r.archivePath !== archivePath),
      ].slice(0, 6);
      screen = "done";
    } catch (e) {
      errorMsg = String(e);
      pushLog(`Error: ${errorMsg}`);
    } finally {
      busy = false;
    }
  }

  async function pauseExtraction() {
    if (!isTauri) return;
    await invoke("pause");
    pushLog("Pause requested (will stop safely after current batch).");
  }

  async function resumeExtraction() {
    if (!isTauri) return;
    errorMsg = null;
    screen = "running";
    busy = true;
    try {
      summary = await invoke<RunSummary>("resume", { archivePath });
      screen = "done";
    } catch (e) {
      errorMsg = String(e);
    } finally {
      busy = false;
    }
  }

  async function restoreArchive() {
    if (!isTauri) return;
    errorMsg = null;
    busy = true;
    try {
      restoreSummary = await invoke<RestoreSummary>("restore", { archivePath });
      pushLog(`Restored archive (${restoreSummary.remaining_entries} remaining entries).`);
    } catch (e) {
      errorMsg = String(e);
    } finally {
      busy = false;
    }
  }

  async function openFolder() {
    if (!isTauri || !outputDir) return;
    try {
      await invoke("open_output_folder", { path: outputDir });
    } catch (e) {
      errorMsg = String(e);
    }
  }

  function handleDrop(e: DragEvent) {
    e.preventDefault();
    dragActive = false;
    const file = e.dataTransfer?.files?.[0] as (File & { path?: string }) | undefined;
    if (file?.path) {
      void runPlan(file.path);
    }
  }

  onMount(() => {
    void loadCapabilities();

    const params = new URLSearchParams(window.location.search);
    if (params.get("demo") === "plan") {
      void runPlan("sample-dataset.zip", "./extracted");
    }

    if (!isTauri) return;

    const unlistenProgress = listen<ProgressEvent>("progress", (ev) => {
      progress = ev.payload;
      if (ev.payload.crossed_halfway) {
        pushLog("Reached halfway point.");
      }
    });
    const unlistenState = listen<{ state: string; message: string }>("state", (ev) => {
      pushLog(`${ev.payload.state}: ${ev.payload.message}`);
    });
    const unlistenWarn = listen<{ code: string; message: string }>("warning", (ev) => {
      pushLog(`Warning [${ev.payload.code}]: ${ev.payload.message}`);
    });
    const unlistenErr = listen<{ message: string }>("error", (ev) => {
      errorMsg = ev.payload.message;
      pushLog(`Error: ${ev.payload.message}`);
    });

    return () => {
      void unlistenProgress.then((fn) => fn());
      void unlistenState.then((fn) => fn());
      void unlistenWarn.then((fn) => fn());
      void unlistenErr.then((fn) => fn());
    };
  });

  const verdictText = $derived.by(() => {
    if (!plan) return "";
    if (!plan.in_place_supported && mode === "InPlace") {
      return `Cannot run in place here: ${plan.reason ?? "truncation unsupported"}`;
    }
    if (plan.fits) {
      const spare = Math.max(0, plan.available - plan.keep_free_margin - plan.peak_needed);
      return `Fits with ${formatBytes(spare)} to spare`;
    }
    const need = Math.max(0, plan.peak_needed - Math.max(0, plan.available - plan.keep_free_margin));
    return `Does not fit: need ${formatBytes(need)} more`;
  });
</script>

<div
  class="shell"
  role="application"
  ondragover={(e) => {
    e.preventDefault();
    dragActive = true;
  }}
  ondragleave={() => (dragActive = false)}
  ondrop={handleDrop}
>
  <header class="topbar">
    <div class="topbar__left">
      {#if screen !== "home"}
        <button
          type="button"
          class="btn btn--sm"
          aria-label="Back"
          onclick={() => {
            errorMsg = null;
            screen = "home";
          }}
        >
          Back
        </button>
      {/if}
      <div>
        <h1 class="topbar__title">Halfway</h1>
        <div class="topbar__sub mono">
          {screen === "plan" && archivePath ? baseName(archivePath) : "Extract in place. Meet your archive halfway."}
        </div>
      </div>
    </div>
    <button
      type="button"
      class="btn btn--sm"
      onclick={() => (screen = screen === "settings" ? "home" : "settings")}
    >
      {screen === "settings" ? "Close" : "Settings"}
    </button>
  </header>

  {#if errorMsg}
    <div class="verdict verdict--bad" role="alert">{errorMsg}</div>
  {/if}

  <main class="main">
    {#if screen === "home"}
      <section class="dropzone" class:dropzone--active={dragActive}>
        <p class="tagline">Extract in place without doubling disk space</p>
        <p class="muted">Read-only archive extraction for ZIP files.</p>
        <button type="button" class="btn btn--primary" onclick={chooseArchive} disabled={busy}>
          Choose archive
        </button>
        <div class="row" style="width: 100%;">
          <input
            type="text"
            class="input mono"
            placeholder="Or enter archive path / URI"
            bind:value={archivePath}
          />
          <button
            type="button"
            class="btn"
            onclick={() => void runPlan(archivePath)}
            disabled={!archivePath.trim() || busy}
          >
            Plan
          </button>
        </div>
      </section>

      {#if recents.length > 0}
        <section class="card">
          <h2 class="card__title">Recent</h2>
          {#each recents as item (item.archivePath)}
            <div class="recent-item">
              <div style="min-width: 0;">
                <div class="mono" style="font-size: 14px; overflow: hidden; text-overflow: ellipsis;">
                  {baseName(item.archivePath)}
                </div>
                <div class="muted mono" style="font-size: 12px;">{item.status}</div>
              </div>
              <button
                type="button"
                class="btn btn--sm"
                onclick={() => void runPlan(item.archivePath, item.outputDir)}
              >
                Open
              </button>
            </div>
          {/each}
        </section>
      {/if}
    {:else if screen === "plan" && plan}
      <section class="card">
        <div class="stats-row">
          <div class="stat">
            <span class="stat__label">Format / Files</span>
            <span class="stat__val mono">{plan.format.toUpperCase()} · {plan.entry_count}</span>
          </div>
          <div class="stat">
            <span class="stat__label">Archive / Out</span>
            <span class="stat__val mono">{formatBytes(plan.archive_bytes)} / {formatBytes(plan.total_uncompressed_bytes)}</span>
          </div>
          <div class="stat">
            <span class="stat__label">Peak needed</span>
            <span class="stat__val mono">{formatBytes(plan.peak_needed)}</span>
          </div>
        </div>

        <DiskLedger
          archiveRemaining={plan.archive_bytes}
          extractedOutput={0}
          availableFree={plan.available}
          reservedMargin={plan.keep_free_margin}
          peakBytes={plan.peak_needed}
        />

        <div class="verdict" class:verdict--ok={plan.fits} class:verdict--bad={!plan.fits}>
          {verdictText}
        </div>

        {#each plan.warnings as w}
          <div class="warning-box">{w}</div>
        {/each}
      </section>

      <section class="card">
        <div class="field">
          <label class="field__label" for="out-dir">Output folder</label>
          <div class="row">
            <input id="out-dir" type="text" class="input mono" bind:value={outputDir} />
            <button type="button" class="btn" onclick={chooseOutputDir}>Browse</button>
          </div>
        </div>

        <label class="checkbox">
          <input
            type="checkbox"
            checked={mode === "KeepArchive"}
            onchange={(e) => {
              mode = (e.currentTarget as HTMLInputElement).checked ? "KeepArchive" : "InPlace";
              void runPlan(archivePath, outputDir);
            }}
          />
          <span>Keep archive (never truncate; requires full space)</span>
        </label>

        {#if mode === "InPlace"}
          <p class="muted">
            In-place mode truncates verified bytes from the end of the archive as files finish.
          </p>
        {/if}

        <div class="row row--wrap">
          <div class="field" style="flex: 1;">
            <label class="field__label" for="collision-sel">If file exists</label>
            <select id="collision-sel" class="input" bind:value={collision}>
              <option value="Refuse">Stop safely</option>
              <option value="Replace">Replace (backup until done)</option>
              <option value="Skip">Skip existing</option>
              <option value="KeepBoth">Keep both</option>
            </select>
          </div>
          <label class="checkbox" style="align-self: flex-end;">
            <input type="checkbox" bind:checked={verifyFirst} />
            <span>Verify first</span>
          </label>
        </div>
      </section>

      <div class="footer-actions">
        <button
          type="button"
          class="btn btn--primary"
          disabled={!plan.fits || busy}
          onclick={startExtraction}
        >
          {mode === "InPlace" ? "Extract in place" : "Extract (keep archive)"}
        </button>
      </div>
    {:else if screen === "running"}
      <section class="card">
        <h2 class="card__title">Running</h2>
        {#if progress}
          <DiskLedger
            archiveRemaining={progress.archive_remaining_bytes}
            extractedOutput={progress.extracted_bytes}
            availableFree={plan?.available ?? 0}
            reservedMargin={plan?.keep_free_margin ?? 0}
            crossedHalfway={progress.crossed_halfway}
          />
          <div class="stats-row">
            <div class="stat">
              <span class="stat__label">Progress</span>
              <span class="stat__val mono">{progress.units_done} / {progress.units_total}</span>
            </div>
            <div class="stat">
              <span class="stat__label">Extracted</span>
              <span class="stat__val mono">{formatBytes(progress.extracted_bytes)}</span>
            </div>
            <div class="stat">
              <span class="stat__label">Archive left</span>
              <span class="stat__val mono">{formatBytes(progress.archive_remaining_bytes)}</span>
            </div>
          </div>
          <p class="muted mono" style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap;">
            {progress.current_path || "Starting..."}
          </p>
        {/if}

        <p class="muted">
          Pause stops cleanly between batches. Nothing is lost if you pause or close.
        </p>

        <button type="button" class="btn btn--danger" onclick={pauseExtraction}>
          Pause safely
        </button>

        <details class="log-drawer">
          <summary class="muted" style="cursor: pointer;">Event log ({logs.length})</summary>
          <ul class="log-list mono">
            {#each logs as line}
              <li>{line}</li>
            {/each}
          </ul>
        </details>
      </section>
    {:else if screen === "done"}
      <section class="card">
        <h2 class="card__title">{summary?.paused ? "Paused safely" : "Done"}</h2>
        {#if summary}
          <div class="stats-row">
            <div class="stat">
              <span class="stat__label">Files</span>
              <span class="stat__val mono">{summary.units_extracted}</span>
            </div>
            <div class="stat">
              <span class="stat__label">Extracted</span>
              <span class="stat__val mono">{formatBytes(summary.bytes_extracted)}</span>
            </div>
            <div class="stat">
              <span class="stat__label">Archive freed</span>
              <span class="stat__val mono">{formatBytes(summary.bytes_freed)}</span>
            </div>
          </div>
        {/if}

        {#if restoreSummary}
          <div class="verdict verdict--ok">
            Archive restored with {restoreSummary.remaining_entries} remaining file(s) ({formatBytes(restoreSummary.restored_archive_size)}).
          </div>
        {/if}

        <div class="footer-actions">
          {#if !isAndroid}
            <button type="button" class="btn btn--primary" onclick={openFolder}>
              Open folder
            </button>
          {/if}
          {#if summary?.paused}
            <button type="button" class="btn btn--primary" onclick={resumeExtraction} disabled={busy}>
              Resume
            </button>
            <p class="muted">Continue extracting the remaining files from the saved journal.</p>
            <button type="button" class="btn" onclick={restoreArchive} disabled={busy}>
              Restore archive
            </button>
            <p class="muted">Rebuild a valid index so the leftover archive can be opened normally.</p>
          {/if}
          <button type="button" class="btn" onclick={() => (screen = "home")}>
            Done
          </button>
        </div>
      </section>
    {:else if screen === "settings"}
      <section class="card">
        <h2 class="card__title">Preferences</h2>
        <div class="field">
          <label class="field__label" for="theme-sel">Theme</label>
          <select id="theme-sel" class="input" bind:value={theme}>
            <option value="system">System</option>
            <option value="dark">Dark</option>
            <option value="light">Light</option>
          </select>
        </div>

        <div class="field">
          <label class="field__label" for="margin-mb">Keep-free margin override (MB, 0 = auto)</label>
          <input id="margin-mb" type="number" min="0" class="input mono" bind:value={keepFreeMarginMb} />
        </div>
      </section>

      {#if capabilities}
        <section class="card">
          <h2 class="card__title">Diagnostics</h2>
          <p class="mono" style="font-size: 13px; margin: 0;">
            Platform: {capabilities.platform} · v{capabilities.version}
          </p>
          <p class="mono" style="font-size: 13px; margin: 0;">
            Truncate check: {capabilities.truncate_ok ? "OK" : "FAILED"} · Free space: {formatBytes(capabilities.available_bytes)}
          </p>
          <p class="muted mono" style="font-size: 12px;">{capabilities.details}</p>
        </section>
      {/if}
    {/if}
  </main>
</div>
