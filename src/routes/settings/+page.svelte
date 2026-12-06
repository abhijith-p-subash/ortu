<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { goto } from "$app/navigation";
  import { platform } from "@tauri-apps/plugin-os";
  import { setTheme, getStoredTheme, type Theme } from "$lib/theme";
  import { ACCENT_PRESETS, getStoredAccent, setAccent } from "$lib/accent";
  import { SHORTCUT_ACTIONS, prettyAccelerator, acceleratorFromEvent, getKeyLabels } from "$lib/shortcuts";
  import { showToast } from "$lib/toast";
  import Toaster from "$lib/Toaster.svelte";
  import "../../app.css";

  let currentPlatform = $state<string>("macos");
  let keyLabels = $derived(getKeyLabels(currentPlatform));

  // ── Theme ──────────────────────────────────────────────
  let currentTheme = $state<Theme>("dark");
  const THEME_OPTIONS: { value: Theme; label: string }[] = [
    { value: "system", label: "System" },
    { value: "light", label: "Light" },
    { value: "dark", label: "Dark" },
  ];
  function selectTheme(t: Theme) { currentTheme = t; setTheme(t); }

  // ── Popup: paste after selecting ───────────────────────
  // Unset counts as on, matching the backend default.
  // ── Linux: key chord used to paste text ──
  const PASTE_SHORTCUTS = [
    { value: "shift-insert", label: "Shift+Insert" },
    { value: "ctrl-v", label: "Ctrl+V" },
  ];
  let pasteShortcut = $state("shift-insert");
  async function loadPasteShortcut() {
    try {
      const v = (await invoke("get_setting", { key: "linux_paste_shortcut" })) as string | null;
      pasteShortcut = v === "ctrl-v" ? v : "shift-insert";
    } catch { /* default Shift+Insert */ }
  }
  async function selectPasteShortcut(value: string) {
    pasteShortcut = value;
    try {
      await invoke("set_setting", { key: "linux_paste_shortcut", value });
    } catch { showToast("Failed to save setting", "error"); }
  }

  let launchAtLogin = $state(true);
  async function loadLaunchAtLogin() {
    try {
      const v = (await invoke("get_setting", { key: "launch_at_login" })) as string | null;
      launchAtLogin = v !== "0";
    } catch { /* default on */ }
  }
  async function toggleLaunchAtLogin() {
    launchAtLogin = !launchAtLogin;
    try {
      await invoke("set_setting", { key: "launch_at_login", value: launchAtLogin ? "1" : "0" });
    } catch { showToast("Failed to save setting", "error"); }
  }

  let hideGrouped = $state(false);
  async function loadHideGrouped() {
    try {
      hideGrouped = (await invoke("get_setting", { key: "hide_grouped_entries" })) === "1";
    } catch { /* default off */ }
  }
  async function toggleHideGrouped() {
    hideGrouped = !hideGrouped;
    try {
      await invoke("set_setting", { key: "hide_grouped_entries", value: hideGrouped ? "1" : "0" });
    } catch { showToast("Failed to save setting", "error"); }
  }

  let currentAccent = $state(getStoredAccent());
  function selectAccent(value: string) {
    setAccent(value);
    currentAccent = getStoredAccent();
  }

  let pasteOnSelect = $state(true);
  async function loadPasteOnSelect() {
    try {
      const v = (await invoke("get_setting", { key: "paste_on_select" })) as string | null;
      pasteOnSelect = v !== "0";
    } catch { /* default on */ }
  }
  async function togglePasteOnSelect() {
    pasteOnSelect = !pasteOnSelect;
    try {
      await invoke("set_setting", { key: "paste_on_select", value: pasteOnSelect ? "1" : "0" });
    } catch { showToast("Failed to save setting", "error"); }
  }

  // ── Privacy: auto-mask secrets ─────────────────────────
  let autoMaskSecrets = $state(false);
  async function loadAutoMask() {
    try {
      const v = (await invoke("get_setting", { key: "auto_mask_secrets" })) as string | null;
      autoMaskSecrets = v === "1";
    } catch { /* default off */ }
  }
  async function toggleAutoMask() {
    autoMaskSecrets = !autoMaskSecrets;
    try {
      await invoke("set_setting", { key: "auto_mask_secrets", value: autoMaskSecrets ? "1" : "0" });
    } catch { showToast("Failed to save setting", "error"); }
  }

  // ── Privacy: skip clips apps mark as confidential ──
  // Unset counts as on, matching the backend default.
  let skipConcealed = $state(true);
  async function loadSkipConcealed() {
    try {
      const v = (await invoke("get_setting", { key: "skip_concealed_clips" })) as string | null;
      skipConcealed = v !== "0";
    } catch { /* default on */ }
  }
  async function toggleSkipConcealed() {
    skipConcealed = !skipConcealed;
    try {
      await invoke("set_setting", { key: "skip_concealed_clips", value: skipConcealed ? "1" : "0" });
    } catch { showToast("Failed to save setting", "error"); }
  }

  // ── History retention ──────────────────────────────────
  // retentionMode: "0" (default, forever) | "reboot" (clear ungrouped & unpinned
  // on every OS reboot) | "7" | "30" | "90" (clear older than N days).
  let retentionMode = $state<string>("0");
  let retentionMax = $state(0);
  const RETENTION_DAYS = [
    { value: "reboot", label: "On reboot" },
    { value: "0", label: "Forever" },
    { value: "7", label: "7 days" },
    { value: "30", label: "30 days" },
    { value: "90", label: "90 days" },
  ];
  const RETENTION_MAX = [
    { value: 0, label: "Unlimited" }, { value: 500, label: "500" },
    { value: 1000, label: "1,000" }, { value: 5000, label: "5,000" },
    { value: 10000, label: "10,000" },
  ];
  const isPreset = (max: number) => RETENTION_MAX.some((opt) => opt.value === max);
  // Applied only on submit: a lower limit deletes entries right away, so it
  // must never take effect halfway through typing a number.
  let customMax = $state("");
  function applyCustomMax(event: SubmitEvent) {
    event.preventDefault();
    const max = Number(customMax);
    if (!Number.isInteger(max) || max < 1) {
      showToast("Enter a whole number of 1 or more", "error");
      return;
    }
    applyRetention(retentionMode, max);
  }
  async function loadRetention() {
    try {
      const d = (await invoke("get_setting", { key: "retention_days" })) as string | null;
      retentionMode = d && d.trim() ? d : "0";
      const m = (await invoke("get_setting", { key: "retention_max_items" })) as string | null;
      retentionMax = m ? parseInt(m) || 0 : 0;
      customMax = isPreset(retentionMax) ? "" : String(retentionMax);
    } catch { /* defaults */ }
  }
  async function applyRetention(mode: string, max: number) {
    retentionMode = mode; retentionMax = max;
    if (isPreset(max)) customMax = "";
    try {
      await invoke("set_setting", { key: "retention_days", value: mode });
      await invoke("set_setting", { key: "retention_max_items", value: String(max) });
      await invoke("manual_cleanup");
      showToast("Retention updated", "success");
    } catch (e) { showToast("Failed: " + e, "error"); }
  }

  // ── Global shortcuts (user-rebindable) ─────────────────
  let customShortcuts = $state<Record<string, string>>({});
  let capturingAction = $state<string | null>(null);
  async function loadShortcuts() {
    try { customShortcuts = (await invoke("get_shortcuts")) as Record<string, string>; }
    catch (e) { console.error("Failed to load shortcuts:", e); }
  }
  function startCapture(action: string) { capturingAction = action; }
  async function applyCapturedShortcut(action: string, accelerator: string) {
    capturingAction = null;
    try {
      await invoke("set_shortcut", { action, accelerator });
      await loadShortcuts();
      showToast("Shortcut updated", "success");
    } catch (e) { showToast(String(e), "error"); }
  }
  async function restoreDefaultShortcuts() {
    capturingAction = null;
    try {
      customShortcuts = (await invoke("reset_shortcuts")) as Record<string, string>;
      showToast("Shortcuts restored to defaults", "success");
    } catch (e) { showToast("Failed to restore: " + e, "error"); }
  }

  function goBack() { goto("/"); }

  function handleKeydown(e: KeyboardEvent) {
    if (capturingAction) {
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") { capturingAction = null; return; }
      const accel = acceleratorFromEvent(e, currentPlatform);
      if (accel) applyCapturedShortcut(capturingAction, accel);
      return;
    }
    if (e.key === "Escape") goBack();
  }

  onMount(() => {
    currentTheme = getStoredTheme();
    (async () => {
      try { currentPlatform = await platform(); } catch { /* keep default */ }
      await Promise.all([loadHideGrouped(), loadLaunchAtLogin(), loadPasteOnSelect(), loadPasteShortcut(), loadAutoMask(), loadSkipConcealed(), loadRetention(), loadShortcuts()]);
    })();
    window.addEventListener("keydown", handleKeydown);
    return () => window.removeEventListener("keydown", handleKeydown);
  });
</script>

<div class="h-screen flex flex-col bg-app text-fg overflow-hidden select-none {currentPlatform === 'macos' ? 'pt-6' : ''}">
  <!-- ── Header ───────────────────────────────────────── -->
  <header class="h-12 shrink-0 flex items-center gap-3 px-3 border-b border-overlay/[0.09] " data-tauri-drag-region>
    <button onclick={goBack} aria-label="Back"
      class="h-[28px] w-[28px] flex items-center justify-center rounded-lg text-fg/55 hover:text-fg/90 hover:bg-overlay/[0.09] transition-colors">
      <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polyline points="15 18 9 12 15 6"/></svg>
    </button>
    <div class="flex items-center gap-2">
      <svg xmlns="http://www.w3.org/2000/svg" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" class="text-fg/55"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/></svg>
      <span class="text-[13px] font-semibold text-fg/88 tracking-tight">Settings</span>
    </div>
  </header>

  <!-- ── Body ─────────────────────────────────────────── -->
  <div class="flex-1 overflow-y-auto custom-scrollbar">
    <div class="max-w-2xl mx-auto p-5 space-y-6">

      <!-- Startup -->
      <section class="space-y-3">
        <div class="text-[9px] font-semibold uppercase tracking-[0.1em] text-fg/30">Startup</div>
        <div class="flex items-start justify-between gap-4 p-3.5 bg-surface rounded-xl border border-overlay/[0.08]">
          <div class="min-w-0">
            <div class="text-[13px] font-medium text-fg/80">Start at login</div>
            <p class="text-[11px] text-fg/45 mt-0.5 leading-relaxed">Open Ortu in the tray when you sign in.</p>
          </div>
          <button
            role="switch"
            aria-checked={launchAtLogin}
            aria-label="Toggle start at login"
            onclick={toggleLaunchAtLogin}
            class="relative shrink-0 mt-0.5 h-[22px] w-[38px] rounded-full transition-colors {launchAtLogin ? 'bg-accent' : 'bg-overlay/[0.18]'}"
          >
            <span class="absolute top-[2px] left-[2px] h-[18px] w-[18px] rounded-full bg-white shadow transition-transform {launchAtLogin ? 'translate-x-[16px]' : ''}"></span>
          </button>
        </div>
      </section>

      <!-- Groups -->
      <section class="space-y-3">
        <div class="text-[9px] font-semibold uppercase tracking-[0.1em] text-fg/30">Groups</div>
        <div class="flex items-start justify-between gap-4 p-3.5 bg-surface rounded-xl border border-overlay/[0.08]">
          <div class="min-w-0">
            <div class="text-[13px] font-medium text-fg/80">Hide grouped entries from history</div>
            <p class="text-[11px] text-fg/45 mt-0.5 leading-relaxed">History and its search only show entries that are in none of your groups. Open a group to see and search its entries.</p>
          </div>
          <button
            role="switch"
            aria-checked={hideGrouped}
            aria-label="Toggle hiding grouped entries"
            onclick={toggleHideGrouped}
            class="relative shrink-0 mt-0.5 h-[22px] w-[38px] rounded-full transition-colors {hideGrouped ? 'bg-accent' : 'bg-overlay/[0.18]'}"
          >
            <span class="absolute top-[2px] left-[2px] h-[18px] w-[18px] rounded-full bg-white shadow transition-transform {hideGrouped ? 'translate-x-[16px]' : ''}"></span>
          </button>
        </div>
      </section>

      <!-- Appearance -->
      <section class="space-y-3">
        <div class="text-[9px] font-semibold uppercase tracking-[0.1em] text-fg/30">Appearance</div>
        <div class="flex items-start justify-between gap-4 p-3.5 bg-surface rounded-xl border border-overlay/[0.08]">
          <p class="text-[12px] text-fg/50 leading-relaxed pt-1.5 max-w-[220px]">Choose how Ortu looks. <span class="text-fg/75 font-medium">System</span> follows your OS appearance.</p>
          <div role="radiogroup" aria-label="Theme" class="flex shrink-0 rounded-xl bg-overlay/[0.06] border border-overlay/[0.1] p-0.5">
            {#each THEME_OPTIONS as opt}
              <button
                role="radio"
                aria-checked={currentTheme === opt.value}
                onclick={() => selectTheme(opt.value)}
                class="px-3 py-1.5 rounded-lg text-[12px] font-medium transition-colors
                  {currentTheme === opt.value ? 'bg-accent text-accent-fg' : 'text-fg/60 hover:text-fg/90'}"
              >{opt.label}</button>
            {/each}
          </div>
        </div>
        <div class="flex items-center justify-between gap-4 p-3.5 bg-surface rounded-xl border border-overlay/[0.08]">
          <div class="text-[13px] font-medium text-fg/80">Accent color</div>
          <div class="flex shrink-0 items-center gap-1.5">
            {#each ACCENT_PRESETS as preset}
              <button
                aria-label={preset.label}
                aria-pressed={currentAccent === preset.value}
                title={preset.label}
                onclick={() => selectAccent(preset.value)}
                style="background-color: {preset.value}"
                class="h-5 w-5 rounded-full transition-transform hover:scale-110
                  {currentAccent === preset.value ? 'ring-2 ring-fg/70 ring-offset-2 ring-offset-surface' : ''}"
              ></button>
            {/each}
            <input
              type="color"
              aria-label="Custom accent color"
              title="Custom color"
              value={currentAccent}
              oninput={(e) => selectAccent(e.currentTarget.value)}
              class="h-6 w-8 cursor-pointer rounded border border-overlay/[0.15] bg-transparent p-0"
            />
          </div>
        </div>
      </section>

      <!-- Popup -->
      <section class="space-y-3">
        <div class="text-[9px] font-semibold uppercase tracking-[0.1em] text-fg/30">Popup</div>
        <div class="flex items-start justify-between gap-4 p-3.5 bg-surface rounded-xl border border-overlay/[0.08]">
          <div class="min-w-0">
            <div class="text-[13px] font-medium text-fg/80">Paste automatically</div>
            <p class="text-[11px] text-fg/45 mt-0.5 leading-relaxed">Paste the selected entry into the app you were using. Turn it off to only copy it to the clipboard.</p>
          </div>
          <button
            role="switch"
            aria-checked={pasteOnSelect}
            aria-label="Toggle automatic paste"
            onclick={togglePasteOnSelect}
            class="relative shrink-0 mt-0.5 h-[22px] w-[38px] rounded-full transition-colors {pasteOnSelect ? 'bg-accent' : 'bg-overlay/[0.18]'}"
          >
            <span class="absolute top-[2px] left-[2px] h-[18px] w-[18px] rounded-full bg-white shadow transition-transform {pasteOnSelect ? 'translate-x-[16px]' : ''}"></span>
          </button>
        </div>
        {#if currentPlatform === "linux"}
          <div class="flex items-start justify-between gap-4 p-3.5 bg-surface rounded-xl border border-overlay/[0.08]">
            <div class="min-w-0">
              <div class="text-[13px] font-medium text-fg/80">Paste shortcut</div>
              <p class="text-[11px] text-fg/45 mt-0.5 leading-relaxed">Keys sent to paste text. Shift+Insert also works in terminals; choose Ctrl+V for apps that ignore it.</p>
            </div>
            <div role="radiogroup" aria-label="Paste shortcut" class="flex shrink-0 rounded-xl bg-overlay/[0.06] border border-overlay/[0.1] p-0.5">
              {#each PASTE_SHORTCUTS as opt}
                <button
                  role="radio"
                  aria-checked={pasteShortcut === opt.value}
                  onclick={() => selectPasteShortcut(opt.value)}
                  class="px-2.5 py-1.5 rounded-lg text-[11px] font-medium transition-colors
                    {pasteShortcut === opt.value ? 'bg-accent text-accent-fg' : 'text-fg/60 hover:text-fg/90'}"
                >{opt.label}</button>
              {/each}
            </div>
          </div>
        {/if}
      </section>

      <!-- Privacy -->
      <section class="space-y-3">
        <div class="text-[9px] font-semibold uppercase tracking-[0.1em] text-fg/30">Privacy</div>
        <div class="flex items-start justify-between gap-4 p-3.5 bg-surface rounded-xl border border-overlay/[0.08]">
          <div class="min-w-0">
            <div class="text-[13px] font-medium text-fg/80">Auto-mask detected secrets</div>
            <p class="text-[11px] text-fg/45 mt-0.5 leading-relaxed">Automatically encrypt &amp; mask copied passwords, API keys, tokens and SSH keys. You can always reveal and copy them back.</p>
          </div>
          <button
            role="switch"
            aria-checked={autoMaskSecrets}
            aria-label="Toggle auto-mask secrets"
            onclick={toggleAutoMask}
            class="relative shrink-0 mt-0.5 h-[22px] w-[38px] rounded-full transition-colors {autoMaskSecrets ? 'bg-accent' : 'bg-overlay/[0.18]'}"
          >
            <span class="absolute top-[2px] left-[2px] h-[18px] w-[18px] rounded-full bg-white shadow transition-transform {autoMaskSecrets ? 'translate-x-[16px]' : ''}"></span>
          </button>
        </div>
        <div class="flex items-start justify-between gap-4 p-3.5 bg-surface rounded-xl border border-overlay/[0.08]">
          <div class="min-w-0">
            <div class="text-[13px] font-medium text-fg/80">Skip content marked confidential</div>
            <p class="text-[11px] text-fg/45 mt-0.5 leading-relaxed">Don't record copies that the source app marks as confidential or temporary, e.g. passwords from 1Password, Bitwarden or KeePassXC.</p>
          </div>
          <button
            role="switch"
            aria-checked={skipConcealed}
            aria-label="Toggle skip confidential content"
            onclick={toggleSkipConcealed}
            class="relative shrink-0 mt-0.5 h-[22px] w-[38px] rounded-full transition-colors {skipConcealed ? 'bg-accent' : 'bg-overlay/[0.18]'}"
          >
            <span class="absolute top-[2px] left-[2px] h-[18px] w-[18px] rounded-full bg-white shadow transition-transform {skipConcealed ? 'translate-x-[16px]' : ''}"></span>
          </button>
        </div>
      </section>

      <!-- History -->
      <section class="space-y-3">
        <div class="text-[9px] font-semibold uppercase tracking-[0.1em] text-fg/30">History</div>
        <div class="p-3.5 bg-surface rounded-xl border border-overlay/[0.08] space-y-3">
          <div class="flex items-center justify-between gap-3">
            <span class="text-[12px] text-fg/60">Keep history for</span>
            <div class="flex shrink-0 rounded-lg bg-overlay/[0.06] border border-overlay/[0.1] p-0.5">
              {#each RETENTION_DAYS as opt}
                <button onclick={() => applyRetention(opt.value, retentionMax)}
                  class="px-2 py-1 rounded-md text-[11px] font-medium transition-colors {retentionMode === opt.value ? 'bg-accent text-accent-fg' : 'text-fg/60 hover:text-fg/90'}">{opt.label}</button>
              {/each}
            </div>
          </div>
          <div class="flex items-center justify-between gap-3">
            <span class="text-[12px] text-fg/60">Max items</span>
            <div class="flex shrink-0 rounded-lg bg-overlay/[0.06] border border-overlay/[0.1] p-0.5">
              {#each RETENTION_MAX as opt}
                <button onclick={() => applyRetention(retentionMode, opt.value)}
                  class="px-2 py-1 rounded-md text-[11px] font-medium transition-colors {retentionMax === opt.value ? 'bg-accent text-accent-fg' : 'text-fg/60 hover:text-fg/90'}">{opt.label}</button>
              {/each}
            </div>
          </div>
          <form onsubmit={applyCustomMax} class="flex items-center justify-end gap-2">
            <label for="custom-max" class="text-[11px] {isPreset(retentionMax) ? 'text-fg/40' : 'text-accent font-medium'}">Custom</label>
            <input
              id="custom-max"
              type="text"
              inputmode="numeric"
              placeholder="e.g. 20000"
              bind:value={customMax}
              class="w-24 rounded-md border bg-overlay/[0.04] px-2 py-1 text-right text-[11px] text-fg/80 focus:outline-none
                {isPreset(retentionMax) ? 'border-overlay/[0.12]' : 'border-accent'}"
            />
            <button type="submit" class="px-2 py-1 rounded-md text-[11px] font-medium text-fg/60 border border-overlay/[0.12] hover:text-fg/90">Set</button>
          </form>
          <p class="text-[10px] text-fg/40 leading-relaxed">
            {#if retentionMode === "reboot"}<span class="text-fg/60">On reboot</span> clears all ungrouped &amp; unpinned items every time your computer restarts.{:else}History is kept across restarts; older ungrouped items are cleared per the limits above.{/if}
            Pinned items and items in your groups are always kept.
          </p>
        </div>
      </section>

      <!-- Global shortcuts -->
      <section class="space-y-3">
        <div class="flex items-center justify-between">
          <div class="text-[9px] font-semibold uppercase tracking-[0.1em] text-fg/30">Global Shortcuts</div>
          <button onclick={restoreDefaultShortcuts} class="text-[10px] font-medium text-fg/45 hover:text-accent transition-colors">Restore defaults</button>
        </div>
        <div class="bg-surface rounded-xl border border-overlay/[0.08] divide-y divide-overlay/[0.06]">
          {#each SHORTCUT_ACTIONS as action}
            <div class="flex items-center justify-between gap-3 p-3.5">
              <div class="min-w-0">
                <div class="text-[13px] font-medium text-fg/80">{action.label}</div>
                <p class="text-[11px] text-fg/45 mt-0.5 leading-relaxed">{action.description}</p>
              </div>
              {#if capturingAction === action.id}
                <button onclick={() => (capturingAction = null)}
                  class="shrink-0 h-[28px] px-3 rounded-lg border border-accent/40 bg-accent/[0.1] text-[11px] font-semibold text-accent animate-pulse">
                  Press keys… (Esc)
                </button>
              {:else}
                <button onclick={() => startCapture(action.id)} title="Click, then press the new key combination"
                  class="kbd shrink-0 h-[28px] min-w-[64px] px-3 text-[12px] font-semibold hover:border-accent/50 hover:text-accent transition-colors">
                  {prettyAccelerator(customShortcuts[action.id] ?? "", currentPlatform)}
                </button>
              {/if}
            </div>
          {/each}
        </div>
        <p class="text-[10px] text-fg/40 leading-relaxed">Click a shortcut, then press a key combination (must include {keyLabels.mod}, {keyLabels.alt}, or {keyLabels.shift}). If the OS or another app already uses it, the change is rejected.</p>
      </section>

    </div>
  </div>
</div>

<!-- Toasts (unified) -->
<Toaster />
