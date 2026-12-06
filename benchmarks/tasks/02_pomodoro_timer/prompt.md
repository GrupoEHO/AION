# Task 02: Pomodoro Focus Timer

Build a Pomodoro countdown timer with:
1. Configurable total seconds (`#S_total`, default `10`) and remaining seconds (`#S_left`), plus a strict boolean `#S_running` and `#S_alarm_open`.
2. Computed progress percentage `#C_pct` (`#S_left * 100 / #S_total`) driving both a circular `RING` and linear `PROG` indicator, and formatted time `FMT_TIME(#S_left)`.
3. Start/Pause toggle button and Reset button invoking a reusable `#ACT_reset` action.
4. `@tick` handler decrementing `#S_left` while running and `> 0`, and an atomic guard block when `#S_running && #S_left == 0` that calls `BEEP()`, `NOTIFY(...)`, opens the completion `MODAL`, and stops the timer.
5. Zero layout overflow on `390x844` and `1440x900`.
