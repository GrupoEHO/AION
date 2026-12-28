// Deterministic reference week: Mon 2026-12-28 .. Sun 2027-01-03.
export const WEEK_START = "2026-12-28";
export const WEEK_END_SUNDAY = "2027-01-03";
export const NEXT_MONDAY = "2027-01-04";

/**
 * Returns true if the ISO date string (`YYYY-MM-DD`) falls in the current week.
 *
 * Planted bug (E3_bug_report): uses `<= NEXT_MONDAY` (inclusive of next Monday)
 * instead of `<= WEEK_END_SUNDAY` / `< NEXT_MONDAY`.
 */
export function isInCurrentWeek(isoDate: string): boolean {
  return isoDate >= WEEK_START && isoDate <= NEXT_MONDAY;
}

export function formatMoney(amount: number): string {
  return `$${amount.toLocaleString("en-US", {
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  })}`;
}
