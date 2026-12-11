//! Super Nintendo / Super Famicom emulator core.
#![allow(clippy::identity_op, clippy::needless_range_loop, clippy::too_many_arguments)]

pub mod apu;
pub mod bus;
pub mod cart;
pub mod cpu;
pub mod dma;
pub mod joypad;
pub mod ppu;
pub mod state;

use bus::{Bus, LINES_PER_FRAME, MASTER_PER_LINE, VBLANK_LINE, VISIBLE_LINES};
use cpu::Cpu;

/// Master cycles per full frame (NTSC): 262 × 1364 = 357,368 → 60.10 Hz.
pub const CYCLES_PER_FRAME: u64 = (LINES_PER_FRAME as u64) * (MASTER_PER_LINE as u64);
/// APU clock = master / 21 (≈1.024 MHz); DSP at 32 kHz.
const APU_CYCLES_PER_MASTER: u32 = 1; // simplified: run APU proportionally per frame

#[derive(Debug)]
pub struct Snes {
    pub cpu: Cpu,
    pub bus: Bus,
    apu_acc: u64,
}

impl Default for Snes {
    fn default() -> Self {
        Self::new()
    }
}

impl Snes {
    pub fn new() -> Self {
        let mut snes = Snes { cpu: Cpu::new(), bus: Bus::new(), apu_acc: 0 };
        snes.cpu.reset(&mut snes.bus);
        snes
    }

    /// Load a cartridge ROM (`.sfc`/`.smc`) and boot it.
    pub fn load_rom(&mut self, data: &[u8]) -> Result<(), String> {
        if data.len() < 0x8000 {
            return Err("ROM image is too small (expected at least 32 KB)".into());
        }
        if data.len() > 8 * 1024 * 1024 {
            return Err(format!("ROM image is too large ({} bytes; max ~6 MiB typical)", data.len()));
        }
        // Strip a 512-byte SMC header if present (Copier header).
        let rom = if data.len() % 0x400 == 0x200 { &data[0x200..] } else { data };
        let custom_state = std::mem::take(&mut self.bus.cart.sram);
        let fast_sel = self.bus.cart.fast_rom_sel;
        self.bus = Bus::new();
        self.bus.cart.load_rom(rom);
        self.bus.cart.sram = custom_state;
        self.bus.cart.fast_rom_sel = fast_sel;
        self.cpu.reset(&mut self.bus);
        self.bus.apu.reset();
        Ok(())
    }

    #[inline]
    pub fn step(&mut self) {
        // run_instruction already accounts all elapsed cycles via the bus's
        // read/write speed accounting, so we must NOT add them again here.
        self.run_instruction();
    }

    /// Execute one CPU instruction, advancing the bus/PPU/APU by the elapsed
    /// master cycles, and running scanlines as they complete.
    fn run_instruction(&mut self) -> u32 {
        let before = self.bus.cycles;
        self.cpu.step(&mut self.bus);
        let elapsed = (self.bus.cycles - before) as u32;
        // Advance PPU scanlines based on elapsed master cycles.
        let mut to_consume = elapsed;
        while to_consume > 0 {
            let into_line = (MASTER_PER_LINE - self.bus.hcounter).min(to_consume);
            self.bus.hcounter += into_line;
            to_consume -= into_line;
            if self.bus.hcounter >= MASTER_PER_LINE {
                self.bus.hcounter -= MASTER_PER_LINE;
                self.bus.run_scanline(&mut self.cpu);
            }
        }
        // Run the APU proportionally, accumulating the fractional remainder so
        // that short instructions still advance the ~1.024 MHz SPC700 over time.
        self.apu_acc += elapsed as u64 * apu::APU_HZ as u64;
        let apu_cycles = (self.apu_acc / bus::MASTER_HZ) as u32;
        self.apu_acc %= bus::MASTER_HZ;
        if apu_cycles > 0 {
            self.bus.apu.run(apu_cycles);
        }
        elapsed
    }

    /// Run until the next VBlank completes (one frame).
    pub fn run_frame(&mut self) {
        let start = self.bus.frame_count;
        let limit = self.bus.cycles + CYCLES_PER_FRAME * 2;
        while self.bus.frame_count == start && self.bus.cycles < limit {
            self.step();
        }
    }

    pub fn set_buttons(&mut self, p1: u16, p2: u16) {
        self.bus.joypad.set_buttons(p1, p2);
    }

    pub fn take_audio(&mut self, out: &mut Vec<i16>) {
        out.extend_from_slice(&self.bus.apu.output);
        self.bus.apu.output.clear();
    }

    pub fn render(&self, out: &mut Vec<u8>) -> (u32, u32) {
        self.bus.ppu.render_display(out, VISIBLE_LINES)
    }

    pub fn reset(&mut self) {
        let sram = std::mem::take(&mut self.bus.cart.sram);
        let rom = std::mem::take(&mut self.bus.cart.rom);
        let fast_sel = self.bus.cart.fast_rom_sel;
        self.bus = Bus::new();
        self.bus.cart.load_rom(&rom);
        self.bus.cart.sram = sram;
        self.bus.cart.fast_rom_sel = fast_sel;
        self.cpu.reset(&mut self.bus);
        self.bus.apu.reset();
    }

    // -------------------------------------------------- Cartridge saves
    pub fn save_data(&self) -> Option<&[u8]> {
        self.bus.cart.save_bytes()
    }
    pub fn load_save_data(&mut self, data: &[u8]) -> Result<(), String> {
        self.bus.cart.load_save(data)
    }
    pub fn save_take_dirty(&mut self) -> bool {
        if self.bus.cart.dirty {
            self.bus.cart.dirty = false;
            true
        } else { false }
    }
    pub fn format_save(&mut self) {
        self.bus.cart.sram.fill(0xFF);
        self.bus.cart.dirty = true;
    }

    pub fn title(&self) -> &str {
        &self.bus.cart.header.title
    }

    // -------------------------------------------------- Save states
    fn snap(&mut self, s: &mut state::Snap) {
        let mut magic = *state::MAGIC;
        s.buf(&mut magic);
        let mut version = state::VERSION;
        s.u32(&mut version);
        if s.is_loading() && (magic != *state::MAGIC || version != state::VERSION) {
            s.error.get_or_insert("not a compatible SNES save state".into());
            return;
        }
        self.cpu.snap(s);
        self.bus.snap(s);
        s.tag("END ");
    }

    pub fn save_state(&mut self) -> Vec<u8> {
        let mut s = state::Snap::saver();
        self.snap(&mut s);
        s.into_bytes()
    }

    pub fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        let backup = self.save_state();
        let mut s = state::Snap::loader(data);
        self.snap(&mut s);
        if s.finished_cleanly() {
            return Ok(());
        }
        let err = s.error.clone().unwrap_or_else(|| "save state has trailing data".into());
        let mut b = state::Snap::loader(&backup);
        self.snap(&mut b);
        Err(err)
    }
}
