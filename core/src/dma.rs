//! 8-channel general-purpose DMA and HDMA (horizontal-blank DMA), used for
//! fast VRAM/CGRAM/OAM/WRAM fills, scroll changes and raster effects.

use crate::bus::Bus;
use crate::state::Snap;

#[derive(Debug, Clone, Copy, Default)]
pub struct DmaChannel {
    pub dmap: u8,    // 0x4300: transfer mode, direction, A-bus step
    pub bbad: u8,    // 0x4301: B-bus address (0x2100-0x21FF target port)
    pub src: u32,    // 0x4302/03/04: A-bus source/dest address (24-bit)
    pub size: u16,   // 0x4305/06: transfer count (DMA) / HDMA table addr
    pub hdma_bank: u8, // 0x4307: HDMA indirect bank
    pub hdma_addr: u16, // 0x4308/09: HDMA table address
    pub hdma_line: u8,  // 0x430A: HDMA line counter / repeat
    // HDMA runtime
    pub hdma_active: bool,
    pub hdma_do_transfer: bool,
    pub hdma_indirect: bool,
}

#[derive(Debug, Clone)]
pub struct Dma {
    pub channels: [DmaChannel; 8],
    pub enabled: u8,     // MDMAEN
    pub hdma_enabled: u8, // HDMAEN
}

impl Default for Dma {
    fn default() -> Self {
        Self::new()
    }
}

impl Dma {
    pub fn new() -> Self {
        Dma { channels: [DmaChannel::default(); 8], enabled: 0, hdma_enabled: 0 }
    }

    pub fn read(&self, reg: u16) -> u8 {
        let ch = ((reg - 0x4300) >> 4) as usize & 7;
        let sub = (reg & 0x0F) as u8;
        let c = &self.channels[ch];
        match sub {
            0x00 => c.dmap,
            0x01 => c.bbad,
            0x02 => (c.src & 0xFF) as u8,
            0x03 => ((c.src >> 8) & 0xFF) as u8,
            0x04 => ((c.src >> 16) & 0xFF) as u8,
            0x05 => (c.size & 0xFF) as u8,
            0x06 => ((c.size >> 8) & 0xFF) as u8,
            0x07 => c.hdma_bank,
            0x08 => (c.hdma_addr & 0xFF) as u8,
            0x09 => ((c.hdma_addr >> 8) & 0xFF) as u8,
            0x0A => c.hdma_line,
            _ => 0,
        }
    }

    pub fn write(&mut self, reg: u16, v: u8) {
        let ch = ((reg - 0x4300) >> 4) as usize & 7;
        let sub = (reg & 0x0F) as u8;
        let c = &mut self.channels[ch];
        match sub {
            0x00 => { c.dmap = v; c.hdma_indirect = v & 0x40 != 0; }
            0x01 => c.bbad = v,
            0x02 => c.src = (c.src & 0xFFFF00) | v as u32,
            0x03 => c.src = (c.src & 0xFF00FF) | ((v as u32) << 8),
            0x04 => c.src = (c.src & 0x00FFFF) | ((v as u32) << 16),
            0x05 => c.size = (c.size & 0xFF00) | v as u16,
            0x06 => c.size = (c.size & 0x00FF) | ((v as u16) << 8),
            0x07 => c.hdma_bank = v,
            0x08 => c.hdma_addr = (c.hdma_addr & 0xFF00) | v as u16,
            0x09 => c.hdma_addr = (c.hdma_addr & 0x00FF) | ((v as u16) << 8),
            0x0A => c.hdma_line = v,
            _ => {}
        }
    }

    pub fn write_enable(&mut self, _v: u8) {}
    pub fn write_hdma_enable(&mut self, _v: u8) {}
}

/// Execute all channels enabled in MDMAEN (bit per channel).
pub fn run_dma(bus: &mut Bus, enable: u8) {
    for ch in 0..8 {
        if enable & (1 << ch) == 0 { continue; }
        let c = bus.dma.channels[ch];
        let dir = c.dmap & 0x80 != 0; // false = A->B, true = B->A
        let mode = c.dmap & 0x07;
        let a_step = if c.dmap & 0x08 == 0 { 1i32 } else { -1i32 }; // fixed otherwise
        let a_fixed = c.dmap & 0x10 != 0;
        // bytes per unit: 1,2,2,4 depending on mode
        let unit: u32 = match mode {
            0 => 1, 1 => 2, 2 => 2, 3 => 4, 4 => 4, 5 => 4, 6 => 2, 7 => 4, _ => 1,
        };
        let count = if c.size == 0 { 0x10000 } else { c.size as u32 };
        let mut a = c.src;
        let b = c.bbad as u32;
        let b_bus_addr = 0x2100 + c.bbad as u32;
        for _ in 0..count {
            if dir {
                // B -> A: read from B-bus register, write to A-bus
                let val = bus_read_b(bus, b_bus_addr);
                bus.write(a, val);
            } else {
                // A -> B: read from A-bus, write to B-bus register
                let val = bus.read(a);
                bus_write_b(bus, b_bus_addr, val);
            }
            if !a_fixed {
                a = (a as i32 + a_step) as u32;
            }
        }
        bus.dma.channels[ch].src = a;
        bus.dma.channels[ch].size = 0;
        bus.add_cycles(count * 8);
    }
    bus.dma.enabled = 0;
}

/// Initialise HDMA at the start of the frame.
pub fn run_hdma_init(bus: &mut Bus) {
    let enable = bus.dma.hdma_enabled;
    for ch in 0..8 {
        let c = bus.dma.channels[ch];
        bus.dma.channels[ch].hdma_active = enable & (1 << ch) != 0;
        if enable & (1 << ch) == 0 { continue; }
        // load first line counter
        let mut addr = c.hdma_addr;
        let line = bus.read((c.hdma_bank as u32) << 16 | addr as u32);
        addr = addr.wrapping_add(1);
        bus.dma.channels[ch].hdma_line = line;
        bus.dma.channels[ch].hdma_addr = addr;
        bus.dma.channels[ch].hdma_do_transfer = line & 0x80 == 0; // not "repeat last"
        do_hdma_transfer(bus, ch);
    }
}

/// Run HDMA for one scanline.
pub fn run_hdma_line(bus: &mut Bus) {
    for ch in 0..8 {
        if !bus.dma.channels[ch].hdma_active { continue; }
        let c = bus.dma.channels[ch];
        let mut line = c.hdma_line;
        if line == 0 {
            // reload
            let mut addr = c.hdma_addr;
            line = bus.read((c.hdma_bank as u32) << 16 | addr as u32);
            addr = addr.wrapping_add(1);
            bus.dma.channels[ch].hdma_addr = addr;
            bus.dma.channels[ch].hdma_line = line;
            if line == 0 {
                bus.dma.channels[ch].hdma_active = false;
                continue;
            }
        }
        let do_xfer = line & 0x80 == 0;
        bus.dma.channels[ch].hdma_line = (line & 0x7F).wrapping_sub(1) | (line & 0x80);
        if do_xfer {
            do_hdma_transfer(bus, ch);
        }
    }
}

fn do_hdma_transfer(bus: &mut Bus, ch: usize) {
    let c = bus.dma.channels[ch];
    let mode = c.dmap & 0x07;
    let bytes: u32 = match mode { 0 => 1, 1 => 2, 2 => 2, 3 => 4, 4 => 4, _ => 1 };
    let b_bus_addr = 0x2100 + c.bbad as u32;
    let mut addr = c.hdma_addr;
    for _ in 0..bytes {
        let val = if c.hdma_indirect {
            bus.read((c.hdma_bank as u32) << 16 | addr as u32)
        } else {
            bus.read(((c.src >> 16) as u32) << 16 | addr as u32)
        };
        bus_write_b(bus, b_bus_addr, val);
        addr = addr.wrapping_add(1);
    }
    bus.dma.channels[ch].hdma_addr = addr;
}

// Write to a B-bus register address (PPU 0x21xx etc.) through the bus I/O path.
fn bus_write_b(bus: &mut Bus, addr: u32, v: u8) {
    // B-bus addresses are 0x2100-0x21FF; route through the I/O write path.
    let full = 0x00_2100 | (addr & 0xFF);
    // emulate by calling write_data on the I/O region
    bus.write_io(full, v);
}

fn bus_read_b(bus: &mut Bus, addr: u32) -> u8 {
    let full = 0x00_2100 | (addr & 0xFF);
    bus.read_io(full)
}

impl Dma {
    pub fn hdma_init(&mut self, _bus: &mut Bus) {}
    pub fn hdma_run_line(&mut self, _bus: &mut Bus) {}

    pub fn snap(&mut self, s: &mut Snap) {
        s.tag("DMA ");
        s.u8(&mut self.enabled);
        s.u8(&mut self.hdma_enabled);
        for c in self.channels.iter_mut() {
            s.u8(&mut c.dmap);
            s.u8(&mut c.bbad);
            s.u32(&mut c.src);
            s.u16(&mut c.size);
            s.u8(&mut c.hdma_bank);
            s.u16(&mut c.hdma_addr);
            s.u8(&mut c.hdma_line);
            s.bool(&mut c.hdma_active);
            s.bool(&mut c.hdma_do_transfer);
            s.bool(&mut c.hdma_indirect);
        }
        s.tag("ENDD");
    }
}
