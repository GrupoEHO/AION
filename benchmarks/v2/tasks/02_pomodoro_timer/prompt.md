# Focus Timer

Build a countdown focus timer (Pomodoro style) that works on phones and desktops.

- The session length is 10 seconds by default.
- The remaining time is shown as `mm:ss` (for example `00:07`).
- The remaining time is also shown as a percentage of the session (for example `70%`), and
  visually with both a circular progress indicator and a horizontal progress bar.
- One button starts and pauses the countdown. Another button resets it to the full session
  length and stops it.
- The countdown goes down one second per second while running and never goes below zero.
- When it reaches zero: play a sound, send a system notification, stop the timer and show a
  "Session complete" dialog that the user can close.
- The layout must fit a 390×844 phone screen and a 1440×900 desktop window without
  horizontal scrolling.

Use the element ids from the attached element table so automated tests can find them.
