# Task 06: Interactive Canvas Sketchpad

Build an interactive vector drawing pad using `CANVAS` with:
1. A drawing commands signal (`#S_cmds:list<map<str,any>>`) bound to a `CANVAS` widget (`w:340, h:280`).
2. `@tap` and `@drag` handlers on the `CANVAS` pushing a statically valid `circle` command at `(item.x, item.y)` using the active brush color (`#S_brush`) and radius `8`.
3. Brush color selector (`#2563EB`, `#EF4444`, `#22C55E`) and a Clear button that resets `#S_cmds = []`.
4. Computed stroke counter `#C_strokes = COUNT(#S_cmds)`.
5. Zero layout overflow on `390x844` and `1440x900`.
