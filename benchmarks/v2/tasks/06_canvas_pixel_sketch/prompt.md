# Sketchpad

Build a simple drawing pad that works on phones and desktops.

- A drawing area of 340×280 pixels.
- Tapping or dragging on the drawing area paints a dot of radius 8 at the pointer position,
  using the current brush color.
- Three brush colors are available as buttons: blue `#2563EB` (default), red `#EF4444` and
  green `#22C55E`. The current color is shown as text (its hex code).
- The screen shows how many dots have been painted.
- An Undo button removes the last dot, and a Clear button removes all dots.
- The layout must fit a 390×844 phone screen and a 1440×900 desktop window without
  horizontal scrolling.

Use the element ids from the attached element table so automated tests can find them.
