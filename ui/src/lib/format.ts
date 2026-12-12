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

export function baseName(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts.length > 0 ? parts[parts.length - 1] : path;
}
