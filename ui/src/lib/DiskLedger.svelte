<script lang="ts">
  import { formatBytes } from "./format";

  interface Props {
    archiveRemaining: number;
    extractedOutput: number;
    availableFree: number;
    reservedMargin: number;
    peakBytes?: number | null;
    crossedHalfway?: boolean;
  }

  let {
    archiveRemaining,
    extractedOutput,
    availableFree,
    reservedMargin,
    peakBytes = null,
    crossedHalfway = false,
  }: Props = $props();

  const totalScope = $derived(
    Math.max(1, archiveRemaining + extractedOutput + availableFree + reservedMargin)
  );
  // Show a quiet proportional slice for "other files" on disk so all 5 ledger segments are visible
  const otherFiles = $derived(Math.round(totalScope * 0.12));
  const grandTotal = $derived(
    Math.max(1, otherFiles + archiveRemaining + extractedOutput + availableFree + reservedMargin)
  );

  const pct = (val: number) => `${Math.max(0, Math.min(100, (val / grandTotal) * 100)).toFixed(2)}%`;

  const isHalfway = $derived(
    crossedHalfway ||
      (archiveRemaining > 0 &&
        extractedOutput > 0 &&
        Math.abs(archiveRemaining - extractedOutput) <= Math.max(4096, archiveRemaining * 0.05))
  );

  const peakPct = $derived(
    peakBytes !== null && peakBytes > 0
      ? Math.min(
          98,
          ((otherFiles + archiveRemaining + peakBytes) / grandTotal) * 100
        ).toFixed(2)
      : null
  );

  const ariaSummary = $derived(
    `Archive remaining ${formatBytes(archiveRemaining)}, extracted ${formatBytes(extractedOutput)}, free ${formatBytes(availableFree)}, reserved ${formatBytes(reservedMargin)}`
  );
</script>

<div class="ledger-wrap">
  <div
    class="ledger-bar"
    role="progressbar"
    aria-label="Live disk ledger"
    aria-valuetext={ariaSummary}
  >
    <div class="ledger-seg ledger-seg--other" style:width={pct(otherFiles)} title="Other files"></div>
    <div
      class="ledger-seg ledger-seg--archive"
      style:width={pct(archiveRemaining)}
      title={`Archive remaining: ${formatBytes(archiveRemaining)}`}
    ></div>
    <div
      class="ledger-seg ledger-seg--output"
      style:width={pct(extractedOutput)}
      title={`Extracted output: ${formatBytes(extractedOutput)}`}
    ></div>
    <div
      class="ledger-seg ledger-seg--free"
      style:width={pct(Math.max(0, availableFree - reservedMargin))}
      title={`Free space: ${formatBytes(availableFree)}`}
    ></div>
    <div
      class="ledger-seg ledger-seg--margin"
      style:width={pct(reservedMargin)}
      title={`Reserved margin: ${formatBytes(reservedMargin)}`}
    ></div>

    {#if peakPct !== null}
      <div class="ledger-peak" style:left={`${peakPct}%`} title={`Peak need: ${formatBytes(peakBytes)}`}>
        <span class="ledger-peak__label">peak</span>
      </div>
    {/if}

    {#if isHalfway}
      <div class="ledger-halfway-tick" aria-live="polite">
        <span>halfway</span>
      </div>
    {/if}
  </div>

  <div class="ledger-legend mono">
    <span><i class="dot dot--archive"></i>Archive {formatBytes(archiveRemaining)}</span>
    <span><i class="dot dot--output"></i>Extracted {formatBytes(extractedOutput)}</span>
    <span><i class="dot dot--free"></i>Free {formatBytes(availableFree)}</span>
    <span><i class="dot dot--margin"></i>Margin {formatBytes(reservedMargin)}</span>
  </div>
</div>
