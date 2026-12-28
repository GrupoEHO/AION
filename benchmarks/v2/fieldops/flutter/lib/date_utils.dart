// Deterministic reference week: Mon 2026-12-28 .. Sun 2027-01-03.
const String kWeekStart = '2026-12-28';
const String kWeekEndSunday = '2027-01-03';
const String kNextMonday = '2027-01-04';

/// Returns true if the ISO date string (`YYYY-MM-DD`) falls in the current week.
///
/// Planted bug (E3_bug_report): uses `<= 0` against [kNextMonday] (inclusive of
/// next Monday) instead of [kWeekEndSunday] / `< 0` against [kNextMonday].
bool isInCurrentWeek(String isoDate) {
  return isoDate.compareTo(kWeekStart) >= 0 &&
      isoDate.compareTo(kNextMonday) <= 0;
}

String formatMoney(double amount) {
  return '\$${amount.toStringAsFixed(2)}';
}
