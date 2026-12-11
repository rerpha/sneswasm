//! SNES memory bus: 24-bit address space, WRAM (128 KB), cartridge mapping,
//! all hardware registers (PPU, APU ports, 5A22 math units, joypad, DMA,
//! NMI/H/V counters) and master-clock cycle accounting.
//!
//! Every `read`/`write` adds the access's region speed to `cycles`, so the CPU
//! timing falls out of the real memory accesses.

use crate::apu::Apu;
use crate::cart::Cart;
use crate::cpu::Cpu;
use crate::dma::Dma;
use crate::joypad::Joypad;
use crate::ppu::Ppu;
use crate::state::Snap;

pub const WRAM_SIZE: usize = 128 * 1024;

// Master clock timing (NTSC).
pub const MASTER_HZ: u64 = 21_477_272;
pub const MASTER_PER_LINE: u32 = 1364;
pub const LINES_PER_FRAME: u32 = 262;
pub const VBLANK_LINE: u32 = 225; // VBlank starts at scanline 225 (0-indexed)
pub const VISIBLE_LINES: u32 = 224;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Ntsc,
    Pal,
}

#[derive(Debug)]
pub struct Bus {
    pub wram: Vec<u8>,
    pub open_bus: u8,
    pub cart: Cart,
    pub ppu: Ppu,
    pub apu: Apu,
    pub dma: Dma,
    pub joypad: Joypad,
    pub cycles: u64, // master clock cycles
    pub region: Region,
    // 5A22 hardware registers
    pub nmi_enabled: bool,
    pub nmi_autoack: bool,
    pub htimer_enabled: bool,
    pub vtimer_enabled: bool,
    pub htimer_value: u16,
    pub vtimer_value: u16,
    pub nmi_pending_out: bool, // NMI line to CPU
    pub irq_timer: bool,       // H/V timer IRQ line to CPU
    pub irq_pending_out: bool,
    // multiplication/division units
    pub wrmpya: u8,
    pub wrdivl: u16,
    pub wrdivh: u8,
    pub rdmpy: u32, // 16-bit product / 16-bit quotient
    pub rddiv: u16, // remainder
    // WRAM port
    pub wram_addr: u32,
    // H/V counters (dots)
    pub hcounter: u32,
    pub vcounter: u32,
    pub frame_count: u64,
    pub in_vblank: bool,
    pub even_frame: bool,
    pub autojoy_busy: bool,
    pub autojoy_done: bool,
    // debug
    pub tty: String,
    pub unhandled_op: u64,
    pub unhandled_io: u64,
}

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}

impl Bus {
    pub fn new() -> Self {
        Bus {
            wram: vec![0; WRAM_SIZE],
            open_bus: 0,
            cart: Cart::new(),
            ppu: Ppu::new(),
            apu: Apu::new(),
            dma: Dma::new(),
            joypad: Joypad::new(),
            cycles: 0,
            region: Region::Ntsc,
            nmi_enabled: false,
            nmi_autoack: false,
            htimer_enabled: false,
            vtimer_enabled: false,
            htimer_value: 0x1FF,
            vtimer_value: 0x1FF,
            nmi_pending_out: false,
            irq_timer: false,
            irq_pending_out: false,
            wrmpya: 0,
            wrdivl: 0,
            wrdivh: 0,
            rdmpy: 0,
            rddiv: 0,
            wram_addr: 0,
            hcounter: 0,
            vcounter: 0,
            frame_count: 0,
            in_vblank: false,
            even_frame: true,
            autojoy_busy: false,
            autojoy_done: false,
            tty: String::new(),
            unhandled_op: 0,
            unhandled_io: 0,
        }
    }

    #[inline]
    pub fn add_cycles(&mut self, n: u32) {
        self.cycles += n as u64;
    }

    // Region speed in master cycles per access.
    fn speed(&self, addr: u32) -> u32 {
        let bank = (addr >> 16) as u8;
        match bank {
            0x7E | 0x7F => 6, // WRAM (fast)
            0x00..=0x3F | 0x80..=0xBF => {
                let lo = addr as u16;
                if lo < 0x2000 { 6 }       // WRAM mirror
                else if lo < 0x6000 { 8 }   // I/O
                else if lo < 0x8000 { 8 }   // SRAM / reserved
                else if bank < 0x80 { self.cart.slow_speed() } // slow ROM
                else { self.cart.fast_speed() }            // fast ROM
            }
            _ => self.cart.fast_speed(), // banks 40-7D (slow), C0-FF (fast): ask cart
        }
    }

    // -------------------------------------------------- public read/write
    #[inline]
    pub fn read(&mut self, addr: u32) -> u8 {
        self.add_cycles(self.speed(addr));
        self.read_data(addr)
    }
    #[inline]
    pub fn write(&mut self, addr: u32, v: u8) {
        self.add_cycles(self.speed(addr));
        self.write_data(addr, v);
    }

    pub fn read16_reset(&mut self, addr: u32) -> u16 {
        // Read reset/interrupt vectors (always from ROM/wherever, no register side effects).
        let lo = self.peek(addr) as u16;
        let hi = self.peek(addr.wrapping_add(1)) as u16;
        lo | (hi << 8)
    }

    fn peek(&self, addr: u32) -> u8 {
        // Non-side-effecting read used for vectors (bank 0x00 region).
        let bank = (addr >> 16) as u8;
        let lo = addr as u16;
        match bank {
            0x7E => self.wram[lo as usize],
            0x7F => self.wram[0x10000 + lo as usize],
            0x00..=0x3F | 0x80..=0xBF if lo < 0x2000 => self.wram[(lo & 0x1FFF) as usize],
            _ => self.cart.read(addr),
        }
    }

    fn read_data(&mut self, addr: u32) -> u8 {
        let bank = (addr >> 16) as u8;
        let lo = addr as u16;
        match (bank, lo) {
            // WRAM
            (0x7E, _) => self.wram[lo as usize],
            (0x7F, _) => self.wram[0x10000 + lo as usize],
            (b, l) if (b <= 0x3F || (0x80..=0xBF).contains(&b)) && l < 0x2000 => {
                self.wram[(l & 0x1FFF) as usize]
            }
            // I/O region 0x2000-0x5FFF in banks 00-3F / 80-BF
            (b, l) if (b <= 0x3F || (0x80..=0xBF).contains(&b)) && (0x2000..=0x5FFF).contains(&l) => {
                self.read_io(addr)
            }
            // Cartridge (ROM + SRAM) everywhere else
            _ => self.cart.read(addr),
        }
    }

    fn write_data(&mut self, addr: u32, v: u8) {
        let bank = (addr >> 16) as u8;
        let lo = addr as u16;
        match (bank, lo) {
            (0x7E, _) => self.wram[lo as usize] = v,
            (0x7F, _) => self.wram[0x10000 + lo as usize] = v,
            (b, l) if (b <= 0x3F || (0x80..=0xBF).contains(&b)) && l < 0x2000 => {
                self.wram[(l & 0x1FFF) as usize] = v;
            }
            (b, l) if (b <= 0x3F || (0x80..=0xBF).contains(&b)) && (0x2000..=0x5FFF).contains(&l) => {
                self.write_io(addr, v);
            }
            _ => self.cart.write(addr, v),
        }
    }

    // -------------------------------------------------- I/O registers
    pub(crate) fn read_io(&mut self, addr: u32) -> u8 {
        let reg = (addr & 0xFFFF) as u16;
        match reg {
            0x2100..=0x213F => {
                let hblank = self.hcounter < 248 || self.hcounter >= 1096;
                self.ppu.read(reg, self.in_vblank, hblank, self.even_frame, self.hcounter, self.vcounter)
            }
            0x2140..=0x217F => {
                // APU ports
                let idx = (reg - 0x2140) as usize & 3;
                self.apu.read_port(idx)
            }
            0x2180 => {
                let v = self.wram[self.wram_addr as usize & (WRAM_SIZE - 1)];
                self.wram_addr = self.wram_addr.wrapping_add(1);
                v
            }
            0x2134..=0x2137 => {
                let hblank = self.hcounter < 248 || self.hcounter >= 1096;
                self.ppu.read(reg, self.in_vblank, hblank, self.even_frame, self.hcounter, self.vcounter)
            }
            0x2181 => (self.wram_addr & 0xFF) as u8,
            0x2182 => ((self.wram_addr >> 8) & 0xFF) as u8,
            0x2183 => ((self.wram_addr >> 16) & 0x01) as u8,
            0x4210..=0x4217 => self.read_cpu_reg(reg),
            0x4218..=0x421F => self.joypad.read_auto(reg),
            0x4016 | 0x4017 => self.joypad.read_old(reg),
            0x4300..=0x437F => self.dma.read(reg),
            _ => {
                self.unhandled_io = self.unhandled_io.saturating_add(1);
                self.open_bus
            }
        }
    }

    pub(crate) fn write_io(&mut self, addr: u32, v: u8) {
        let reg = (addr & 0xFFFF) as u16;
        match reg {
            0x2100..=0x213F => self.ppu.write(reg, v),
            0x2140..=0x217F => {
                let idx = (reg - 0x2140) as usize & 3;
                self.apu.write_port(idx, v);
            }
            0x2180 => {
                self.wram[self.wram_addr as usize & (WRAM_SIZE - 1)] = v;
                self.wram_addr = self.wram_addr.wrapping_add(1);
            }
            0x2181 => self.wram_addr = (self.wram_addr & !0xFF) | v as u32,
            0x2182 => self.wram_addr = (self.wram_addr & !0xFF00) | ((v as u32) << 8),
            0x2183 => self.wram_addr = (self.wram_addr & !0x010000) | (((v & 1) as u32) << 16),
            0x2200 => {
                // multiplication write
                self.wrmpya = v;
            }
            0x2202 => {
                // multiply: wrmpya * v
                self.rdmpy = (self.wrmpya as u32).wrapping_mul(v as u32) & 0xFFFF;
            }
            0x2203 | 0x2204 => {
                // division dividend low/high
                if reg == 0x2203 { self.wrdivl = (self.wrdivl & 0xFF00) | v as u16; }
                else { self.wrdivl = (self.wrdivl & 0x00FF) | ((v as u16) << 8); }
            }
            0x2205 => {
                // divide wrdivl / v (8-bit divisor)
                let d = v as u16;
                if d != 0 {
                    self.rdmpy = (self.wrdivl / d) as u32;
                    self.rddiv = self.wrdivl % d;
                } else {
                    self.rdmpy = 0xFFFF;
                    self.rddiv = self.wrdivl;
                }
            }
            0x4200 => {
                // NMITIME: NMI enable, H/V timer IRQ enable, auto-joypad
                self.nmi_enabled = v & 0x80 != 0;
                self.nmi_autoack = v & 0x20 != 0;
                self.htimer_enabled = v & 0x10 != 0;
                self.vtimer_enabled = v & 0x08 != 0;
                self.joypad.auto_read = v & 0x01 != 0;
                if !self.nmi_enabled { self.nmi_pending_out = false; }
            }
            0x4201 => {} // IO port (write-only)
            0x4202 => self.wrmpya = v, // WRMPYA / multiplicand A
            0x4203 => {
                // multiplicand B written -> product ready
                self.rdmpy = (self.wrmpya as u32).wrapping_mul(v as u32) & 0xFFFF;
            }
            0x4204 => self.wrdivl = (self.wrdivl & 0xFF00) | v as u16, // WRDIVL
            0x4205 => self.wrdivl = (self.wrdivl & 0x00FF) | ((v as u16) << 8), // WRDIVH
            0x4206 => {
                self.wrdivh = v;
                let d = v as u16;
                if d != 0 {
                    self.rdmpy = (self.wrdivl / d) as u32;
                    self.rddiv = self.wrdivl % d;
                } else {
                    self.rdmpy = 0xFFFF;
                    self.rddiv = self.wrdivl;
                }
            }
            0x4207 => self.htimer_value = (self.htimer_value & 0xFF00) | v as u16,
            0x4208 => self.htimer_value = (self.htimer_value & 0x00FF) | ((v as u16) << 8),
            0x4209 => self.vtimer_value = (self.vtimer_value & 0xFF00) | v as u16,
            0x420A => self.vtimer_value = (self.vtimer_value & 0x00FF) | ((v as u16) << 8),
            0x420B => { let e = v; crate::dma::run_dma(self, e); }   // MDMAEN
            0x420C => { self.dma.hdma_enabled = v; }, // HDMAEN
            0x420D => self.cart.set_fast_rom(v & 0x01 != 0), // MEMSEL (fast ROM speed)
            0x4016 => self.joypad.write_old(reg, v),
            0x4017 => {}
            0x4300..=0x437F => self.dma.write(reg, v),
            _ => {
                self.unhandled_io = self.unhandled_io.saturating_add(1);
            }
        }
        self.open_bus = v;
    }

    fn read_cpu_reg(&mut self, reg: u16) -> u8 {
        match reg {
            0x4210 => {
                // RDNMI: bit 7 = NMI flag
                let v = if self.nmi_pending_out { 0x80 } else { 0 } | 0x02; // version nibble low
                if self.nmi_autoack { self.nmi_pending_out = false; }
                v
            }
            0x4211 => {
                // TIMEUP: bit 7 = H/V timer IRQ flag
                let v = if self.irq_timer { 0x80 } else { 0 };
                self.irq_timer = false;
                v
            }
            0x4212 => {
                // HVBJOY: bit 7 = vblank, bit 6 = hblank, bit 0 = auto-joypad busy
                let vblank = if self.in_vblank { 0x80 } else { 0 };
                let hblank = if self.hcounter < 248 || self.hcounter >= 1096 { 0x40 } else { 0 }; // approximate
                let autojoy = if self.autojoy_busy { 0x01 } else { 0 };
                vblank | hblank | autojoy | (if self.autojoy_done { 0 } else { 0 })
            }
            0x4213 => 0, // IO port read
            0x4214 => (self.rdmpy & 0xFF) as u8,     // RDIVL
            0x4215 => ((self.rdmpy >> 8) & 0xFF) as u8, // RDIVH
            0x4216 => (self.rddiv & 0xFF) as u8,      // RDDIVL / RDMPYL
            0x4217 => ((self.rddiv >> 8) & 0xFF) as u8, // RDDIVH / RDMPYH
            _ => self.open_bus,
        }
    }

    // -------------------------------------------------- per-scanline PPU timing
    /// Advance exactly one scanline: render the line, update H/V counters and
    /// raise NMI/IRQ. Called by the top-level Snes frame runner.
    pub fn run_scanline(&mut self, cpu: &mut Cpu) {
        let line = self.vcounter;
        // VBlank transition
        if line == VBLANK_LINE && !self.in_vblank {
            self.in_vblank = true;
            self.ppu.begin_vblank();
            if self.nmi_enabled {
                self.nmi_pending_out = true;
                cpu.nmi_pending = true;
            }
            // auto-joypad read
            if self.joypad.auto_read {
                self.joypad.latch_and_read();
                self.autojoy_done = true;
            }
        }
        if line == 0 {
            self.in_vblank = false;
            self.autojoy_done = false;
            self.ppu.frame_started();
        }

        // Render the visible lines into the framebuffer.
        if line < VISIBLE_LINES {
            self.ppu.render_line(line);
        }

        // H/V timer IRQ
        let mut timer_irq = false;
        if self.vtimer_enabled && line == self.vtimer_value as u32 {
            timer_irq = true;
        }
        if self.htimer_enabled && self.hcounter == self.htimer_value as u32 {
            timer_irq = true;
        }
        if timer_irq {
            self.irq_timer = true;
            cpu.irq_pending = true;
        }

        // HDMA setup on the first line of the frame (line 0).
        if line == 0 {
            crate::dma::run_hdma_init(self);
        }
        // HDMA transfer during active display (each scanline).
        if line > 0 && line < VBLANK_LINE {
            crate::dma::run_hdma_line(self);
        }

        self.vcounter += 1;
        if self.vcounter >= LINES_PER_FRAME {
            self.vcounter = 0;
            self.frame_count += 1;
            self.even_frame = !self.even_frame;
        }
        self.hcounter = 0;
    }

    pub fn snap(&mut self, s: &mut Snap) {
        s.tag("BUS ");
        s.vec_u8(&mut self.wram);
        s.u8(&mut self.open_bus);
        s.u64(&mut self.cycles);
        s.bool(&mut self.nmi_enabled);
        s.bool(&mut self.nmi_autoack);
        s.bool(&mut self.htimer_enabled);
        s.bool(&mut self.vtimer_enabled);
        s.u16(&mut self.htimer_value);
        s.u16(&mut self.vtimer_value);
        s.bool(&mut self.nmi_pending_out);
        s.bool(&mut self.irq_timer);
        s.bool(&mut self.irq_pending_out);
        s.u8(&mut self.wrmpya);
        s.u16(&mut self.wrdivl);
        s.u8(&mut self.wrdivh);
        s.u32(&mut self.rdmpy);
        s.u16(&mut self.rddiv);
        s.u32(&mut self.wram_addr);
        s.u32(&mut self.hcounter);
        s.u32(&mut self.vcounter);
        s.u64(&mut self.frame_count);
        s.bool(&mut self.in_vblank);
        s.bool(&mut self.even_frame);
        s.bool(&mut self.autojoy_busy);
        s.bool(&mut self.autojoy_done);
        self.cart.snap(s);
        self.ppu.snap(s);
        self.apu.snap(s);
        self.dma.snap(s);
        self.joypad.snap(s);
        s.tag("ENDB");
    }
}
