---
name: silo-controller
description: Work on SILO's gamepad and keyboard input. Use when adding a button mapping, changing navigation repeat or dead zones, implementing hold gestures, or touching the gilrs polling thread.
---

# SILO controller input

## One vocabulary

Keyboard, pointer and gamepad all produce `Action` (`src/input.rs`). The
application only sees actions, so there is one focus model and one set of
navigation rules. Adding a button means adding an `Action` arm and a mapping — not
a second focus index.

| Input | Action |
| --- | --- |
| D-pad (buttons or axes), left stick | `Up` / `Down` / `Left` / `Right` |
| A (South) / Enter / Space | `Select` |
| B (East) / Escape | `Back` |
| LB / RB (LeftTrigger / RightTrigger) | `PreviousGame` / `NextGame` |
| X (West) | hold-to-delete (not wired in the Slint shell yet) |
| Start, Y, Select | unbound |

Face buttons map by **position**, never vendor label, so the same code is right on
every pad.

## Threading

One OS thread owns `Gilrs` and pushes actions through an `mpsc` channel; the render
thread drains it from a 16 ms Slint `Timer` with `try_recv`. Never read the device
queue on the render thread, never sleep the render thread.

## Timing

- Poll 16 ms.
- Repeat delay 320 ms, then every 140 ms.
- Dead zone 0.35 with release at 0.7× (see `silo-iced::controller` for the full
  model with axis origins).
- Delete hold: the renderer uses a 5 s X hold; `silo-iced` uses 900 ms for its
  removal gesture. Confirm which screen you are matching before changing it.

Repeat and hold are measured in elapsed time, never frames, so they behave the
same at any refresh rate.

## Testing

The mapping is unit-tested. Pad behaviour itself needs hardware: this machine has
no controller, so a press walkthrough is unverified — say so rather than implying
it was exercised. The tested Iced model in `silo-iced/src/controller.rs` is the
reference for dead zones, hysteresis, d-pad-as-axes and per-origin handover, and is
the intended source for the shared `silo-controller` crate.
