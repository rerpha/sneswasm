//! SNES cartridge: ROM + SRAM backup memory, with LoROM/HiROM (and extended)
//! bank mapping and internal header parsing.

use crate::state::Snap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Map {
    LoRom,
    HiRom,
    ExLoRom,
    ExHiRom,
}

#[derive(Debug, Clone)]
pub struct RomHeader {
    pub title: String,
    pub map: Map,
    pub rom_size: usize,
    pub sram_size: usize,
    pub fast: bool,     // cartridge runs in fast mode (ROM speed flag in header)
    pub region: u8,
    pub checksum_ok: bool,
}

impl Default for RomHeader {
    fn default() -> Self {
        RomHeader {
            title: String::new(), map: Map::LoRom, rom_size: 0, sram_size: 0,
            fast: false, region: 0, checksum_ok: false,
        }
    }
}

#[derive(Debug)]
pub struct Cart {
    pub rom: Vec<u8>,
    pub sram: Vec<u8>,
    pub header: RomHeader,
    pub fast_rom_sel: bool, // MEMSEL (0x420D bit 0): fast ROM access
    pub dirty: bool,
}

impl Default for Cart {
    fn default() -> Self {
        Self::new()
    }
}

impl Cart {
    pub fn new() -> Self {
        Cart {
            rom: Vec::new(),
            sram: Vec::new(),
            header: RomHeader::default(),
            fast_rom_sel: false,
            dirty: false,
        }
    }

    pub fn load_rom(&mut self, data: &[u8]) {
        self.rom = data.to_vec();
        // pad to power of two for clean mirroring
        let mut size = 0x8000;
        while size < self.rom.len() {
            size <<= 1;
        }
        if self.rom.len() < size {
            self.rom.resize(size, 0);
        }
        self.header = parse_header(&self.rom);
        // allocate SRAM
        let kb = self.header.sram_size;
        if kb > 0 {
            self.sram = vec![0xFF; kb * 1024];
        } else {
            self.sram.clear();
        }
        self.dirty = false;
    }

    pub fn set_fast_rom(&mut self, on: bool) {
        self.fast_rom_sel = on;
    }

    /// Master cycles for a "fast" ROM access (bank 0x80+ or MEMSEL fast).
    #[inline]
    pub fn fast_speed(&self) -> u32 {
        6
    }
    /// Master cycles for a "slow" ROM access.
    #[inline]
    pub fn slow_speed(&self) -> u32 {
        8
    }

    pub fn read(&self, addr: u32) -> u8 {
        let bank = (addr >> 16) as u8;
        let lo = addr as u16;
        match self.header.map {
            Map::LoRom | Map::ExLoRom => self.read_lorom(bank, lo),
            Map::HiRom | Map::ExHiRom => self.read_hirom(bank, lo),
        }
    }

    pub fn write(&mut self, addr: u32, v: u8) {
        let bank = (addr >> 16) as u8;
        let lo = addr as u16;
        match self.header.map {
            Map::LoRom | Map::ExLoRom => self.write_lorom(bank, lo, v),
            Map::HiRom | Map::ExHiRom => self.write_hirom(bank, lo, v),
        }
    }

    // -------------------------------------------------- LoROM
    fn read_lorom(&self, bank: u8, lo: u16) -> u8 {
        // SRAM: banks 0x70-0x7D (and fast mirror 0xF0-0xFD), 0x0000-0x7FFF. Larger
        // SRAM spans consecutive banks; fold both mirror ranges with (bank & 0x0F).
        if (0x70..=0x7D).contains(&bank) || (0xF0..=0xFD).contains(&bank) {
            if lo < 0x8000 && !self.sram.is_empty() {
                let off = ((bank & 0x0F) as usize) * 0x8000 + lo as usize;
                return self.sram[off & (self.sram.len() - 1)];
            }
        }
        // ROM: 0x8000-0xFFFF in all banks except 7E/7F (handled by bus).
        let rom_off = ((bank as usize & 0x7F) * 0x8000) + ((lo as usize) & 0x7FFF);
        self.rom_get(rom_off)
    }
    fn write_lorom(&mut self, bank: u8, lo: u16, v: u8) {
        if (0x70..=0x7D).contains(&bank) || (0xF0..=0xFD).contains(&bank) {
            if lo < 0x8000 && !self.sram.is_empty() {
                let off = ((bank & 0x0F) as usize) * 0x8000 + lo as usize;
                let n = self.sram.len(); self.sram[off & (n - 1)] = v;
                self.dirty = true;
                return;
            }
        }
    }

    // -------------------------------------------------- HiROM
    fn read_hirom(&self, bank: u8, lo: u16) -> u8 {
        // SRAM: banks 0x30-0x3F (and 0xB0-0xBF mirror), 0x6000-0x7FFF (2 KB per bank).
        // Fold the mirror with (bank & 0x0F); larger SRAM spans consecutive banks.
        if (0x30..=0x3F).contains(&bank) || (0xB0..=0xBF).contains(&bank) {
            if (0x6000..=0x7FFF).contains(&lo) && !self.sram.is_empty() {
                let off = ((bank & 0x0F) as usize) * 0x2000 + (lo - 0x6000) as usize;
                return self.sram[off & (self.sram.len() - 1)];
            }
        }
        let rom_off = ((bank as usize & 0x3F) * 0x10000) + (lo as usize);
        self.rom_get(rom_off)
    }
    fn write_hirom(&mut self, bank: u8, lo: u16, v: u8) {
        if (0x30..=0x3F).contains(&bank) || (0xB0..=0xBF).contains(&bank) {
            if (0x6000..=0x7FFF).contains(&lo) && !self.sram.is_empty() {
                let off = ((bank & 0x0F) as usize) * 0x2000 + (lo - 0x6000) as usize;
                let n = self.sram.len(); self.sram[off & (n - 1)] = v;
                self.dirty = true;
                return;
            }
        }
    }

    fn rom_get(&self, off: usize) -> u8 {
        if self.rom.is_empty() {
            return 0;
        }
        if off < self.rom.len() {
            self.rom[off]
        } else {
            self.rom[off % self.rom.len()]
        }
    }

    pub fn save_bytes(&self) -> Option<&[u8]> {
        if self.sram.is_empty() {
            None
        } else {
            Some(&self.sram)
        }
    }
    pub fn load_save(&mut self, data: &[u8]) -> Result<(), String> {
        if self.sram.is_empty() {
            return Err("this cartridge has no SRAM".into());
        }
        if data.len() > self.sram.len() {
            return Err(format!("save too large ({} > {} bytes)", data.len(), self.sram.len()));
        }
        self.sram[..data.len()].copy_from_slice(data);
        self.dirty = true;
        Ok(())
    }

    pub fn snap(&mut self, s: &mut Snap) {
        s.tag("CART");
        s.vec_u8(&mut self.sram);
        s.bool(&mut self.dirty);
        s.bool(&mut self.fast_rom_sel);
        s.tag("ENDC");
    }
}

// -------------------------------------------------- header parsing
pub fn parse_header(rom: &[u8]) -> RomHeader {
    // Try LoROM (header at 0x7FC0) then HiROM (header at 0xFFC0).
    let lo = header_at(rom, 0x7FC0, Map::LoRom);
    let hi = header_at(rom, 0xFFC0, Map::HiRom);
    if hi.checksum_ok && !lo.checksum_ok {
        hi
    } else if lo.checksum_ok {
        lo
    } else if hi.title.len() > lo.title.len() {
        hi
    } else {
        lo
    }
}

fn header_at(rom: &[u8], base: usize, map: Map) -> RomHeader {
    if rom.len() < base + 0x40 {
        return RomHeader { title: String::new(), map, rom_size: 0, sram_size: 0, fast: false, region: 0, checksum_ok: false };
    }
    let title: String = rom[base..base + 21]
        .iter()
        .copied()
        .take_while(|&b| b != 0)
        .filter(|b| b.is_ascii_graphic() || *b == b' ')
        .map(|b| if b.is_ascii() { b as char } else { '?' })
        .collect::<String>()
        .trim()
        .to_string();
    let map_type = rom[base + 0x15]; // 0xFFD5
    let rom_code = rom[base + 0x17]; // 0xFFD7
    let ram_code = rom[base + 0x18]; // 0xFFD8
    let region = rom[base + 0x19];
    let fast = map_type & 0x0F == 0x30 || (map == Map::HiRom); // developer-specific; approximate
    let rom_size = if rom_code <= 11 { 1usize << (10 + rom_code) } else { rom.len() };
    let sram_size = if ram_code <= 7 { 1usize << ram_code } else { 0 }; // KB

    // checksum at 0xFFDE/0xFFE0
    let cksum = u16::from_le_bytes([rom[base + 0x1E], rom[base + 0x1F]]);
    let icksum = u16::from_le_bytes([rom[base + 0x20], rom[base + 0x21]]);
    let mut sum: u16 = 0;
    let mut ranges = [(0usize, rom.len())];
    let _ = &mut ranges;
    // sum all bytes except the checksum bytes
    for (i, &b) in rom.iter().enumerate() {
        if i == base + 0x1E || i == base + 0x1F || i == base + 0x20 || i == base + 0x21 {
            continue;
        }
        sum = sum.wrapping_add(b as u16);
    }
    let computed = sum & 0xFFFF;
    let inverse = computed ^ 0xFFFF;
    let checksum_ok = cksum == computed && (icksum == inverse || icksum == computed);

    let final_map = match map_type & 0xF0 {
        0x20 => Map::LoRom,
        0x30 => Map::HiRom,
        _ => map,
    };
    RomHeader { title, map: final_map, rom_size, sram_size, fast, region, checksum_ok }
}
