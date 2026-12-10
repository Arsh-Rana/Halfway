const UNITS = ["B", "KB", "MB", "GB", "TB", "PB", "EB"] as const;

export function formatBytes(raw: number | string | bigint | null | undefined): string {
  if (raw === null || raw === undefined) return "0 B";
  let val: bigint;
  try {
    if (typeof raw === "bigint") {
      val = raw < 0n ? 0n : raw;
    } else if (typeof raw === "string") {
      const cleaned = raw.trim();
      val = cleaned ? BigInt(cleaned) : 0n;
    } else if (Number.isFinite(raw) && raw > 0) {
      val = BigInt(Math.floor(raw));
    } else {
      val = 0n;
    }
  } catch {
    return "0 B";
  }

  if (val < 1024n) {
    return `${val.toString()} B`;
  }

  let unitIdx = 0;
  let divisor = 1n;
  while (val >= divisor * 1024n && unitIdx < UNITS.length - 1) {
    divisor *= 1024n;
    unitIdx++;
  }
  const tenthsTotal = (val * 10n + divisor / 2n) / divisor;
  const whole = tenthsTotal / 10n;
  const tenths = tenthsTotal % 10n;
  if (unitIdx === 0 || tenths === 0n) {
    return `${whole.toString()} ${UNITS[unitIdx]}`;
  }
  return `${whole.toString()}.${tenths.toString()} ${UNITS[unitIdx]}`;
}

export function formatDuration(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds <= 0) return "a moment";
  if (seconds < 60) return `${Math.ceil(seconds)}s`;
  const mins = Math.floor(seconds / 60);
  if (mins < 60) return `${mins}m`;
  const hrs = Math.floor(mins / 60);
  const remMins = mins % 60;
  return remMins > 0 ? `${hrs}h ${remMins}m` : `${hrs}h`;
}

export function friendlyErrorMessage(rawErr: unknown): string {
  const msg = String(rawErr ?? "").toLowerCase();
  if (msg.includes("os error 2") || msg.includes("os error 3") || msg.includes("not found") || msg.includes("cannot find")) {
    return "We could not find that file or folder. Please pick it again.";
  }
  if (msg.includes("space") || msg.includes("enospc") || msg.includes("disk full")) {
    return "Your device is running low on free space. Free up some room and try again.";
  }
  if (msg.includes("unsafe") || msg.includes("zip-slip") || msg.includes("traversal")) {
    return "We skipped this file because it was in a risky place.";
  }
  if (msg.includes("permission") || msg.includes("denied") || msg.includes("os error 5")) {
    return "Permission was denied for that folder. Please pick a different folder.";
  }
  return "Something went wrong with that file. Check the folder and try again.";
}
