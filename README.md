# sneswasm

> **⚠️ Please don't take this seriously.** This project is purely the output
> of my personal experimenting with vibe coding (AI-assisted programming) —
> specifically built with **Claude GLM 5.2 (`claude-glm-5.2-maas`)**. It isn't
> maintained, reviewed or supported, and nobody should really use it or rely
> on it for anything.

A Super Nintendo / Super Famicom emulator written in Rust and compiled to
WebAssembly, so it runs in a web browser.

**Try it:** https://rerpha.github.io/sneswasm/ — drop in any `.sfc` / `.smc`
game of your own. No BIOS file is needed (the SNES has no BIOS; the cartridge
boots directly), so everything runs locally in your browser.

This follows the same shape as my earlier experiments
[gbawasm](https://github.com/rerpha/gbawasm) (Game Boy Advance) and
[ps1wasm](https://github.com/rerpha/ps1wasm) (PlayStation): a `core` crate with
the hardware, a `web` crate that compiles to WebAssembly and drives a
browser UI, and a `cli` headless runner.

## Run it locally

Needs [Rust](https://rustup.rs) and Node.js 18+:

```sh
rustup target add wasm32-unknown-unknown
npm install
npm run build
npm run serve        # http://localhost:8080
```

`npm test` runs the Rust unit and smoke tests; `npm run test:e2e` runs the
Chromium browser test (after `npm run build`). `tools/fetch-test-assets.sh`
points at where to put optional real-hardware test ROMs.

## Features

- **CPU:** Ricoh 5A22 — a full WDC 65C816S core (24-bit addressing, 8/16-bit
  register sizes, native and 6502 emulation modes, the complete instruction
  set including block move, long addressing and the SEP/REP/XCE mode
  controls), plus the 5A22 hardware registers (8/16-bit multiplication and
  division units, H/V timers, `WAI`/`STP`).
- **PPU:** Scanline renderer for all seven background modes (0–6 tiled
  2/4/8-bpp layers and Mode 7 affine rotation/scaling), 128 OBJ sprites
  (with sizes, flipping, priority and palette), 256-colour BGR555 CGRAM,
  mosaic, windows and basic colour math.
- **Audio:** Sony SPC700 sound CPU running in its own 64 KB RAM with the
  8-voice DSP (BRR sample decoding, ADSR/gain envelopes, echo) mixed to
  32 kHz stereo. The boot handshake is high-level emulated so the main CPU's
  upload routine completes and the console boots.
- **Cartridge:** LoROM and HiROM bank mapping (with extended variants),
  automatic internal-header detection (title, mapper, ROM/RAM size,
  checksum), 512-byte copier-header stripping, and SRAM backup with `.srm`
  import/export. Fast/slow ROM access timing is modelled.
- **DMA:** 8 general-purpose DMA channels plus HDMA for per-scanline raster
  effects (scroll, colour, window changes), with direct and indirect table
  modes.
- **Input:** Two 12-button controllers (D-pad, A/B/X/Y, L/R, Start, Select)
  with auto-joypad read; remappable keyboard, gamepads, and a full on-screen
  touch control deck.
- **Browser UI:** Drag-and-drop ROMs/saves/states, IndexedDB save states
  (4 slots + `.snesstate` export) and automatic per-game `.srm` storage,
  Continue banner, fast-forward (`Tab` / `⏩`), and a 4:3 (or 8:7) display.

## Legal

- Not affiliated with or endorsed by Nintendo. “Super Nintendo”, “Super
  Famicom” and “SNES” are trademarks of Nintendo.
- No Nintendo BIOS, no Nintendo logo data, and no commercial games are
  included anywhere in this repository. The SNES has no BIOS, so none is
  needed; if you use commercial games, use only ones you own.
- Written from public hardware documentation (fullsnes/snes-spx, the
  anomie and byuu notes); no code was copied from other emulators.

Licensed under the [MIT licence](LICENSE).
