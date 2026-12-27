---
type: Design
title: Screen Transition
description: Technical spec of the animation between top-level screens.
tags: [design, ui, motion]
status: stable
---

# Screen Transition

Changing between top-level screens (Lobby, room, Connections, Skills) or between two rooms animates the `.main` area. The sidebar and header stay still. On Linux the new screen appears at once, as [Linux](#linux) explains.

## Behavior

| Phase | Target | Duration | Easing | Effect |
|---|---|---|---|---|
| Out | old screen | 160 ms | `ease-out` | opacity 1 to 0, moves up 6 px, scale .99 |
| In | new screen | 260 ms, starts at 60 ms | `cubic-bezier(.2, .8, .2, 1)` | opacity 0 to 1, rises from 10 px below |

The two phases overlap by about 100 ms, so there is no blank frame.

## Implementation

- `withViewTransition` in `src/lib/viewTransition.ts` wraps the view change in `document.startViewTransition(() => flushSync(...))`. `flushSync` makes React render the new screen before the browser captures it.
- `open` in `src/App.tsx` calls it for every screen change, including room to room, so all screens share the same motion. Opening the room that is already open does not animate.
- `.main` has `view-transition-name: main-view`. The keyframes `view-out` and `view-in` and the `::view-transition-old/new(main-view)` rules are at the end of `src/styles/shell.css`.

## Fallbacks

- `prefers-reduced-motion: reduce` disables the animation: the CSS is inside `no-preference`, and `withViewTransition` skips the API.
- A webview without `startViewTransition` switches screens immediately.
- `withViewTransition` skips the API when the user agent names Linux.

## Linux

The Linux webview is WebKitGTK. On an Intel Raptor Lake GPU, a transition between rooms could hang the GPU. Strix then stopped drawing for 8 seconds or more while the kernel reset the graphics chip. The kernel log showed `GPU HANG: ecode 12:1:84dffffb, in WebKitWebProces`. This was seen with WebKitGTK 2.52.6, Mesa 26.2.4 and kernel 7.0.

The fault can be in WebKitGTK, Mesa or the kernel driver, so Strix does not try to detect affected machines. Every Linux machine skips the transition.

Other heavy drawing could still reach the same fault. If the window freezes, look for the message in the kernel log.

```sh
journalctl -k -b | grep "GPU HANG"
```

If it is there, quit Strix and start it with CPU drawing. Quitting stops the running agent turns.

```sh
WEBKIT_SKIA_ENABLE_CPU_RENDERING=1 strix-app
```

## Limits

The animation covers only the switch. A room still shows its own loading state while its data loads.
