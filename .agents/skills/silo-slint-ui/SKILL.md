---
name: silo-slint-ui
description: Build or change SILO's Slint screens. Use when editing apps/silo-desktop/ui/*.slint, adding a screen, reproducing SILO's dock, wallpaper or statistics composition, or capturing the window for visual review.
---

# SILO Slint UI

## Shape of a scene

- `ui/app.slint` — the window: wallpaper, wash, wordmark, logo/title, statistics,
  dock, hints. Data arrives as `in property`; interaction leaves as `callback`.
- `ui/components/*.slint` — reusable pieces. Inputs explicit, no file access.
- Scenes never read state. `View::sync` in `src/main.rs` pushes values in.

## Layout rules learned the hard way

- Use explicit `x`/`y`/`width`/`height`. A `Stack` measures children against
  infinity, so `Fill` inside it draws past the window.
- Derive from `root.width`/`root.height`; the window is 960×640 to 1920×1080.
- Reserve room for fixed-width content instead of letting it clip:
  `content-x: max(pad, min(pad + logo-w + 40px, width - dock-w - pad))`.
- **Bindings inside a nested conditional lose the root scope** and silently
  evaluate to the property's default (an empty string, a transparent image).
  Bind in the window's scope and toggle with `visible: root.details;` instead.
- Never name a property `enabled`; it is built into every element. Use `usable`
  or `availability`.

## The dock

Draw order is the design: chrome → one shared fill → icons and labels. The fill
covers the focused button's hairline, so no second ring appears and no button
resizes.

```slint
x: focus-index == 5 ? 724px : 4px + focus-index * 140px;
y: 2px; width: 138px; height: 66px;
animate x { duration: 240ms; easing: ease-out; }
```

The 4px oversize stays inside the bar's 6px inset. The Remove tile is a separate
object 22px away so the fill can never overlap Favourite.

Slint has no spring, no `backdrop-filter` and no `:focus-visible`: motion is
easing curves, glass is translucent surfaces, and hover/focus are separate
properties.

## Fonts

Bundled TTFs are registered through `slint::fontique_08` in `services.rs`, after
the backend is selected (the collection belongs to the platform). The scene sets
`default-font-family: "Inter"`; labels use `"JetBrains Mono"`.

## Capturing a screen

```bash
SLINT_BACKEND=winit-software \
SILO_DATA_DIR="$PWD/.verify/fixture" \
SILO_SNAPSHOT="$PWD/.verify/run/shot.png" \
SILO_SNAPSHOT_DETAILS=1 SILO_SNAPSHOT_DOCK=5 \
./target/debug/silo-desktop.exe
```

- The software backend is required: the GL backend returns a blank buffer, and the
  RGBA read-back has alpha 0, which every viewer shows as white. The PNG is
  written as RGB for that reason.
- The capture is physical pixels: 1280×720 logical at 125% scaling is 1600×900.
- Inspect the PNG before saying the screen looks right.
