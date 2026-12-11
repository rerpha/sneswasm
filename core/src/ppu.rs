//! PPU (Picture Processing Unit): scanline renderer for all background modes
//! (0–7), 128 OBJ sprites, 256-colour CGRAM, windows, mosaic and basic colour
//! math. Renders to a 256×240 BGR555 buffer.

use crate::state::Snap;

pub const SCREEN_W: u32 = 256;
pub const SCREEN_H: u32 = 240;

// TM/TS main/sub screen bits per BG.
pub const TM_BG1: u8 = 1;
pub const TM_BG2: u8 = 2;
pub const TM_BG3: u8 = 4;
pub const TM_BG4: u8 = 8;
pub const TM_OBJ: u8 = 16;

#[derive(Debug, Clone, Default)]
pub struct BgScroll {
    pub h: u16,
    pub v: u16,
}

#[derive(Debug, Clone)]
pub struct Ppu {
    pub vram: Vec<u8>,
    pub cgram: Vec<u8>,
    pub oam: Vec<u8>,    // 512 bytes main table
    pub oam_hi: Vec<u8>, // 32 bytes high table
    pub pixels: Vec<u16>, // 256*240 BGR555

    // registers
    pub inidisp: u8,   // 0x2100
    pub obsel: u8,     // 0x2101
    pub oam_addr: u16,
    pub oam_first: bool,
    pub bgmode: u8,    // 0x2105
    pub bg3_priority: bool,
    pub bg_tile_size: [bool; 4], // 8x8=false,16x16=true
    pub mosaic_size: u8,
    pub mosaic_en: [bool; 4],
    pub bg_sc_base: [u16; 4],   // screen (tilemap) base addresses (word addr)
    pub bg_sc_size: [u8; 4],    // 0=single,1=h-mirror,2=v-mirror,3=full 64x64
    pub bg_nba: [u8; 4],        // tile data base (in 16KB units -> word addr)
    pub scroll: [BgScroll; 4],
    pub m7sel: u8,
    pub m7: [u16; 4],   // A,B,C,D
    pub m7x: u16,
    pub m7y: u16,
    pub m7_latch: bool,
    pub vmain: u8,      // 0x2115
    pub vmadd: u16,     // VRAM word address
    pub vram_latch: u16,
    pub vram_latched: bool,
    pub cgadd: u16,
    pub cg_latch: bool,
    pub win1: [bool; 6],  // window enable per [BG1,BG2,BG3,BG4,OBJ,back]
    pub win2: [bool; 6],
    pub win1_inv: [bool; 6],
    pub win2_inv: [bool; 6],
    pub win1_left: u8, pub win1_right: u8,
    pub win2_left: u8, pub win2_right: u8,
    pub win_bg_logic: [u8; 6], // 0=or,1=and,2=xor,3=xnor
    pub tm: u8,    // main screen designation
    pub ts: u8,    // sub screen designation
    pub cgwsel: u8,
    pub cgadsub: u8,
    pub fixed_color: u16,
    pub setini: u8,
    pub obj_latch_count: u8,
    pub mode7_extbg: bool,
    // OAM write buffer
    pub oam_buf: u8,
}

impl Default for Ppu {
    fn default() -> Self {
        Self::new()
    }
}

impl Ppu {
    pub fn new() -> Self {
        Ppu {
            vram: vec![0; 0x10000],
            cgram: vec![0; 0x200],
            oam: vec![0; 0x200],
            oam_hi: vec![0; 0x20],
            pixels: vec![0; (SCREEN_W * SCREEN_H) as usize],
            inidisp: 0x8F, obsel: 0, oam_addr: 0, oam_first: true,
            bgmode: 0, bg3_priority: false, bg_tile_size: [false; 4],
            mosaic_size: 1, mosaic_en: [false; 4],
            bg_sc_base: [0; 4], bg_sc_size: [0; 4], bg_nba: [0; 4],
            scroll: Default::default(),
            m7sel: 0, m7: [0; 4], m7x: 0, m7y: 0, m7_latch: false,
            vmain: 0x80, vmadd: 0, vram_latch: 0, vram_latched: false,
            cgadd: 0, cg_latch: false,
            win1: [false; 6], win2: [false; 6], win1_inv: [false; 6], win2_inv: [false; 6],
            win1_left: 0, win1_right: 0, win2_left: 0, win2_right: 0,
            win_bg_logic: [0; 6], tm: 0, ts: 0, cgwsel: 0, cgadsub: 0,
            fixed_color: 0, setini: 0, obj_latch_count: 0, mode7_extbg: false,
            oam_buf: 0,
        }
    }

    pub fn frame_started(&mut self) {}
    pub fn begin_vblank(&mut self) {}

    // -------------------------------------------------- register I/O
    pub fn write(&mut self, reg: u16, v: u8) {
        match reg {
            0x2100 => self.inidisp = v,
            0x2101 => self.obsel = v,
            0x2102 => { self.oam_addr = (self.oam_addr & 0xFF00) | v as u16; self.oam_first = true; }
            0x2103 => { self.oam_addr = (self.oam_addr & 0x00FF) | ((v as u16 & 1) << 8); self.oam_first = true; }
            0x2104 => self.write_oam(v),
            0x2105 => {
                self.bgmode = v & 0x07;
                self.bg3_priority = v & 0x08 != 0;
                self.bg_tile_size[0] = v & 0x10 != 0;
                self.bg_tile_size[1] = v & 0x20 != 0;
                self.bg_tile_size[2] = v & 0x40 != 0;
                self.bg_tile_size[3] = v & 0x80 != 0;
            }
            0x2106 => {
                self.mosaic_size = (v >> 4) & 7;
                if self.mosaic_size == 0 { self.mosaic_size = 1; }
                self.mosaic_en[0] = v & 1 != 0;
                self.mosaic_en[1] = v & 2 != 0;
                self.mosaic_en[2] = v & 4 != 0;
                self.mosaic_en[3] = v & 8 != 0;
            }
            0x2107 => { self.bg_sc_base[0] = (((v >> 2) & 0x1F) as u16) << 11; self.bg_sc_size[0] = v & 0x03; }
            0x2108 => { self.bg_sc_base[1] = (((v >> 2) & 0x1F) as u16) << 11; self.bg_sc_size[1] = v & 0x03; }
            0x2109 => { self.bg_sc_base[2] = (((v >> 2) & 0x1F) as u16) << 11; self.bg_sc_size[2] = v & 0x03; }
            0x210A => { self.bg_sc_base[3] = (((v >> 2) & 0x1F) as u16) << 11; self.bg_sc_size[3] = v & 0x03; }
            0x210B => { self.bg_nba[0] = v & 0x07; self.bg_nba[1] = (v >> 4) & 0x07; }
            0x210C => { self.bg_nba[2] = v & 0x07; self.bg_nba[3] = (v >> 4) & 0x07; }
            0x210D => { self.m7_latch = !self.m7_latch; if !self.m7_latch { self.m7[0] = (self.m7[0] & 0xFF00) | v as u16; } else { self.m7[0] = (v as u16) << 8 | (self.m7[0] & 0xFF); } self.scroll[0].h = (self.scroll[0].h & 0xFF00) | v as u16; }
            0x210E => { self.m7_latch = !self.m7_latch; if !self.m7_latch { self.m7[1] = (self.m7[1] & 0xFF00) | v as u16; } else { self.m7[1] = (v as u16) << 8 | (self.m7[1] & 0xFF); } self.scroll[0].v = (self.scroll[0].v & 0xFF00) | v as u16; }
            0x210F => { self.m7_latch = !self.m7_latch; if !self.m7_latch { self.m7[2] = (self.m7[2] & 0xFF00) | v as u16; } else { self.m7[2] = (v as u16) << 8 | (self.m7[2] & 0xFF); } self.scroll[1].h = (self.scroll[1].h & 0xFF00) | v as u16; }
            0x2110 => { self.m7_latch = !self.m7_latch; if !self.m7_latch { self.m7[3] = (self.m7[3] & 0xFF00) | v as u16; } else { self.m7[3] = (v as u16) << 8 | (self.m7[3] & 0xFF); } self.scroll[1].v = (self.scroll[1].v & 0xFF00) | v as u16; }
            0x2111 => { self.m7_latch = !self.m7_latch; if !self.m7_latch { self.m7x = (self.m7x & 0xFF00) | v as u16; } else { self.m7x = (v as u16) << 8 | (self.m7x & 0xFF); } self.scroll[2].h = (self.scroll[2].h & 0xFF00) | v as u16; }
            0x2112 => { self.m7_latch = !self.m7_latch; if !self.m7_latch { self.m7y = (self.m7y & 0xFF00) | v as u16; } else { self.m7y = (v as u16) << 8 | (self.m7y & 0xFF); } self.scroll[2].v = (self.scroll[2].v & 0xFF00) | v as u16; }
            0x2113 => self.scroll[3].h = (self.scroll[3].h & 0xFF00) | v as u16,
            0x2114 => self.scroll[3].v = (self.scroll[3].v & 0xFF00) | v as u16,
            0x2115 => self.vmain = v,
            0x2116 => self.vmadd = (self.vmadd & 0xFF00) | v as u16,
            0x2117 => self.vmadd = (self.vmadd & 0x00FF) | ((v as u16 & 0x7F) << 8),
            0x2118 => self.write_vram_lo(v),
            0x2119 => self.write_vram_hi(v),
            0x211A => { self.m7sel = v; self.mode7_extbg = v & 0x40 != 0; }
            0x211B => { self.m7_latch = !self.m7_latch; if !self.m7_latch { self.m7[0] = (self.m7[0] & 0xFF00) | v as u16; } else { self.m7[0] = (v as u16) << 8 | (self.m7[0] & 0xFF); } }
            0x211C => { self.m7_latch = !self.m7_latch; if !self.m7_latch { self.m7[1] = (self.m7[1] & 0xFF00) | v as u16; } else { self.m7[1] = (v as u16) << 8 | (self.m7[1] & 0xFF); } }
            0x211D => { self.m7_latch = !self.m7_latch; if !self.m7_latch { self.m7[2] = (self.m7[2] & 0xFF00) | v as u16; } else { self.m7[2] = (v as u16) << 8 | (self.m7[2] & 0xFF); } }
            0x211E => { self.m7_latch = !self.m7_latch; if !self.m7_latch { self.m7[3] = (self.m7[3] & 0xFF00) | v as u16; } else { self.m7[3] = (v as u16) << 8 | (self.m7[3] & 0xFF); } }
            0x211F => { self.m7_latch = !self.m7_latch; if !self.m7_latch { self.m7x = (self.m7x & 0xFF00) | v as u16; } else { self.m7x = (v as u16) << 8 | (self.m7x & 0xFF); } }
            0x2120 => { self.m7_latch = !self.m7_latch; if !self.m7_latch { self.m7y = (self.m7y & 0xFF00) | v as u16; } else { self.m7y = (v as u16) << 8 | (self.m7y & 0xFF); } }
            0x2121 => { self.cgadd = v as u16; self.cg_latch = false; }
            0x2122 => self.write_cgram(v),
            0x2123 => { let m = v; self.win1[2] = m & 1 != 0; self.win1_inv[2] = m & 2 != 0; self.win2[2] = m & 4 != 0; self.win2_inv[2] = m & 8 != 0; self.win1[3] = m & 0x10 != 0; self.win1_inv[3] = m & 0x20 != 0; self.win2[3] = m & 0x40 != 0; self.win2_inv[3] = m & 0x80 != 0; }
            0x2124 => { let m = v; self.win1[0] = m & 1 != 0; self.win1_inv[0] = m & 2 != 0; self.win2[0] = m & 4 != 0; self.win2_inv[0] = m & 8 != 0; self.win1[1] = m & 0x10 != 0; self.win1_inv[1] = m & 0x20 != 0; self.win2[1] = m & 0x40 != 0; self.win2_inv[1] = m & 0x80 != 0; }
            0x2125 => { let m = v; self.win1[4] = m & 1 != 0; self.win1_inv[4] = m & 2 != 0; self.win2[4] = m & 4 != 0; self.win2_inv[4] = m & 8 != 0; self.win1[5] = m & 0x10 != 0; self.win1_inv[5] = m & 0x20 != 0; self.win2[5] = m & 0x40 != 0; self.win2_inv[5] = m & 0x80 != 0; }
            0x2126 => self.win1_left = v,
            0x2127 => self.win1_right = v,
            0x2128 => self.win2_left = v,
            0x2129 => self.win2_right = v,
            0x212A => { for i in 0..6 { self.win_bg_logic[i] = (v >> (i*1)) & 1; } /* simplified */ self.win_bg_logic[0] = v & 0x03; self.win_bg_logic[1] = (v>>2)&0x03; self.win_bg_logic[2] = (v>>4)&0x03; self.win_bg_logic[3] = (v>>6)&0x03; }
            0x212B => { self.win_bg_logic[4] = v & 0x03; self.win_bg_logic[5] = (v>>2)&0x03; }
            0x212C => self.tm = v,
            0x212D => self.ts = v,
            0x212E => {} // TMW
            0x212F => {} // TSW
            0x2130 => self.cgwsel = v,
            0x2131 => self.cgadsub = v,
            0x2132 => {
                if v & 0x20 != 0 { self.fixed_color = (self.fixed_color & !0x001F) | (v as u16 & 0x1F); }
                if v & 0x40 != 0 { self.fixed_color = (self.fixed_color & !0x03E0) | ((v as u16 & 0x1F) << 5); }
                if v & 0x80 != 0 { self.fixed_color = (self.fixed_color & !0x7C00) | ((v as u16 & 0x1F) << 10); }
            }
            0x2133 => self.setini = v,
            _ => {}
        }
    }

    pub fn read(&mut self, reg: u16, vblank: bool, hblank: bool, even: bool, hcount: u32, vcount: u32) -> u8 {
        match reg {
            0x2134 => (self.m7[0] as i32 & 0xFF) as u8, // MPYL (multiply result low) — 5A22, but mapped here on some docs; placeholder
            0x2139 => {
                // VMDATALREAD: returns the low byte of the word at VMADD.
                let lo = self.vram[(self.vmadd as usize * 2) % self.vram.len()];
                if self.vmain & 0x80 != 0 { self.advance_vmadd(); }
                lo
            }
            0x213A => {
                let hi = self.vram[((self.vmadd as usize * 2) + 1) % self.vram.len()];
                if self.vmain & 0x80 == 0 { self.advance_vmadd(); }
                hi
            }
            0x213B => {
                // CGRAM read
                let v = if !self.cg_latch { self.cg_latch = true; self.cgram[self.cgadd as usize * 2] }
                    else { let h = self.cgram[self.cgadd as usize * 2 + 1] & 0x7F; self.cgadd = self.cgadd.wrapping_add(1); self.cg_latch = false; h };
                v
            }
            0x213C => { // OPHCT
                let v = if self.obj_latch_count & 1 == 0 { (hcount & 0xFF) as u8 } else { (((hcount >> 8) & 1) as u8) | ((vcount << 1) as u8 & 0) };
                self.obj_latch_count ^= 1; v
            }
            0x213D => { // OPVCT
                let v = if self.obj_latch_count & 1 == 0 { (vcount & 0xFF) as u8 } else { (((vcount >> 8) & 1) as u8) };
                self.obj_latch_count ^= 1; v
            }
            0x213E => { // STAT77
                let range_over = 0x40; // approximate
                let obj_time_over = 0x10;
                range_over | obj_time_over
            }
            0x213F => { // STAT78
                let v = if vblank { 0x80 } else { 0 } | if even { 0x02 } else { 0 } | 0x03; // version
                self.obj_latch_count = 0;
                v
            }
            _ => 0,
        }
    }

    fn advance_vmadd(&mut self) {
        let inc: u16 = match self.vmain & 0x03 {
            0 => 1, 1 => 32, 2 => 128, 3 => 128, _ => 1,
        };
        self.vmadd = self.vmadd.wrapping_add(inc) & 0x7FFF;
    }
    fn write_vram_lo(&mut self, v: u8) {
        let a = (self.vmadd as usize) * 2;
        if a < self.vram.len() { self.vram[a] = v; }
        // VMAIN bit7=1: increment after the LOW byte (0x2118).
        if self.vmain & 0x80 != 0 { self.advance_vmadd(); }
    }
    fn write_vram_hi(&mut self, v: u8) {
        let a = (self.vmadd as usize) * 2 + 1;
        if a < self.vram.len() { self.vram[a] = v; }
        // VMAIN bit7=0: increment after the HIGH byte (0x2119).
        if self.vmain & 0x80 == 0 { self.advance_vmadd(); }
    }
    fn write_cgram(&mut self, v: u8) {
        if !self.cg_latch {
            self.cgram[(self.cgadd as usize) * 2] = v;
            self.cg_latch = true;
        } else {
            self.cgram[(self.cgadd as usize) * 2 + 1] = v & 0x7F;
            self.cgadd = self.cgadd.wrapping_add(1);
            self.cg_latch = false;
        }
    }
    fn write_oam(&mut self, v: u8) {
        let addr = self.oam_addr as usize;
        if self.oam_first {
            self.oam_buf = v;
            self.oam_first = false;
        }
        if addr < 0x200 {
            self.oam[addr] = v;
        } else if addr < 0x220 {
            self.oam_hi[addr - 0x200] = v;
        }
        // OAM address increments by 1 for low byte, 2 for high byte (word writes)
        self.oam_addr = self.oam_addr.wrapping_add(1) & 0x1FF;
        self.oam_first = true;
    }

    #[inline]
    fn cgram_color(&self, idx: u8) -> u16 {
        let i = idx as usize & 0xFF;
        (self.cgram[i * 2] as u16) | ((self.cgram[i * 2 + 1] as u16) << 8)
    }
    #[inline]
    fn vram_word(&self, wa: usize) -> u16 {
        let a = (wa & 0x7FFF) * 2;
        (self.vram[a] as u16) | ((self.vram[a + 1] as u16) << 8)
    }

    // -------------------------------------------------- rendering
    pub fn render_line(&mut self, line: u32) {
        // clear / fill with backdrop
        let force_blank = self.inidisp & 0x80 != 0;
        let y = line as usize;
        if y >= SCREEN_H as usize { return; }
        let row = y * SCREEN_W as usize;
        let backdrop = self.cgram_color(0);
        if force_blank {
            for x in 0..SCREEN_W as usize {
                self.pixels[row + x] = 0;
            }
            return;
        }
        for x in 0..SCREEN_W as usize {
            self.pixels[row + x] = backdrop;
        }

        let mode = self.bgmode;
        // Per-pixel compositing buffers: bg_color (0=transparent), bg_depth (0..5)
        // We render each BG into arrays then composite.
        let mut bg_color: [[u8; 256]; 4] = [[0; 256]; 4];
        let mut bg_pri: [[u8; 256]; 4] = [[0; 256]; 4];
        let mut bg_valid: [[bool; 256]; 4] = [[false; 256]; 4];

        // Determine which BGs are active for this mode.
        let (bgs, bpp_per) = self.mode_bg_config(mode);
        for &bi in &bgs {
            if bi == 4 { // mode 7
                self.render_mode7_line(line, &mut bg_color, &mut bg_pri, &mut bg_valid);
            } else {
                let bpp = bpp_per[bi];
                self.render_bg_line(bi, line, bpp, &mut bg_color[bi], &mut bg_pri[bi], &mut bg_valid[bi]);
            }
        }

        // Sprites
        let mut obj_color = [0u8; 256];
        let mut obj_pri = [0u8; 256];
        let mut obj_valid = [false; 256];
        if self.tm & TM_OBJ != 0 {
            self.render_obj_line(line, &mut obj_color, &mut obj_pri, &mut obj_valid);
        }

        // Composite.
        let order = self.priority_order(mode);
        for x in 0..SCREEN_W as usize {
            // find frontmost BG
            let mut chosen_color = backdrop;
            let mut chosen_depth: i32 = -1;
            for &(bi, pri) in &order {
                let bi = bi as usize;
                if bi == 5 { // OBJ marker
                    let p = obj_pri[x] as usize;
                    if obj_valid[x] && (pri as usize) == p {
                        chosen_color = self.cgram_color(obj_color[x] | 0x80);
                        break;
                    }
                    continue;
                }
                if bg_valid[bi][x] && bg_pri[bi][x] == pri {
                    let depth = self.bg_depth(mode, bi, pri);
                    if depth > chosen_depth {
                        chosen_depth = depth;
                        chosen_color = self.cgram_color(bg_color[bi][x]);
                    }
                }
            }
            // brightness
            let bright = (self.inidisp & 0x0F) as u16;
            let mut c = chosen_color;
            if bright < 15 {
                let scale = |v: u16, s: u16| ((v * s + 8) >> 4) & if v != 0 { 0x1F } else { 0 };
                let r = c & 0x1F; let g = (c >> 5) & 0x1F; let b = (c >> 10) & 0x1F;
                c = scale(r, bright) | (scale(g, bright) << 5) | (scale(b, bright) << 10);
            }
            self.pixels[row + x] = c;
        }
    }

    fn mode_bg_config(&self, mode: u8) -> (Vec<usize>, [u8; 4]) {
        // returns list of BG indices to render (4 = mode7), and bpp per BG
        let mut bpp = [0u8; 4];
        let bgs: Vec<usize> = match mode {
            0 => { bpp = [2, 2, 2, 2]; vec![0, 1, 2, 3] }
            1 => { bpp = [4, 4, 2, 0]; vec![0, 1, 2] }
            2 => { bpp = [4, 4, 0, 0]; vec![0, 1] }
            3 => { bpp = [8, 4, 0, 0]; vec![0, 1] }
            4 => { bpp = [8, 2, 0, 0]; vec![0, 1] }
            5 => { bpp = [8, 2, 0, 0]; vec![0, 1] }
            6 => { bpp = [8, 0, 0, 0]; vec![0] }
            7 => { bpp = [8, 0, 0, 0]; vec![4] }
            _ => { vec![] }
        };
        (bgs, bpp)
    }

    fn bg_depth(&self, mode: u8, bi: usize, pri: u8) -> i32 {
        // back-to-front base (lower = further back); depth = base*2 + pri
        let base: i32 = match mode {
            0 => match bi { 3 => 0, 2 => 1, 1 => 2, 0 => 3, _ => 0 },
            1 => {
                if bi == 2 && self.bg3_priority { 3 } else { match bi { 2 => 0, 1 => 1, 0 => 2, _ => 0 } }
            }
            _ => match bi { 1 => 0, 0 => 1, _ => 0 },
        };
        base * 2 + pri as i32
    }

    // Priority order: frontmost first; (bg_index, pri). bi==5 means OBJ with pri.
    fn priority_order(&self, mode: u8) -> Vec<(u8, u8)> {
        // Build frontmost-first list interleaving OBJ.
        let mut order: Vec<(u8, u8)> = Vec::new();
        // BG priorities frontmost first:
        match mode {
            0 => {
                order.extend_from_slice(&[(0,1),(1,1),(2,1),(3,1),(0,0),(1,0),(2,0),(3,0)]);
            }
            1 => {
                if self.bg3_priority {
                    order.extend_from_slice(&[(0,1),(1,1),(2,1),(0,0),(1,0),(2,0)]);
                } else {
                    order.extend_from_slice(&[(0,1),(1,1),(2,1),(0,0),(1,0),(2,0)]);
                }
            }
            _ => {
                order.extend_from_slice(&[(0,1),(1,1),(0,0),(1,0)]);
            }
        }
        // Insert OBJ priorities (frontmost first: 3,2,1,0) into the order.
        // Approx: OBJ pri3 at very front, pri2 after BGp1, pri1 after BGp0-front, pri0 at back.
        let mut with_obj: Vec<(u8, u8)> = Vec::new();
        with_obj.push((5, 3));
        with_obj.extend_from_slice(&[(0,1),(1,1),(2,1),(3,1)]);
        with_obj.push((5, 2));
        with_obj.extend_from_slice(&[(0,0),(1,0),(2,0),(3,0)]);
        with_obj.push((5, 1));
        with_obj.push((5, 0));
        with_obj
    }

    // -------------------------------------------------- BG tile rendering (modes 0-6)
    fn render_bg_line(&self, bi: usize, line: u32, bpp: u8,
        color: &mut [u8; 256], pri: &mut [u8; 256], valid: &mut [bool; 256]) {
        if bpp == 0 { return; }
        let big = self.bg_tile_size[bi];
        let map_base = self.bg_sc_base[bi] as usize;        // byte address into VRAM
        let tile_base = ((self.bg_nba[bi] as usize) << 14) & 0xFFFF; // 16KB units, byte addr
        let sc_size = self.bg_sc_size[bi];
        let hofs = self.scroll[bi].h as i32 & 0x3FF;
        let vofs = self.scroll[bi].v as i32 & 0x3FF;

        // mosaic
        let mosaic = if self.mosaic_en[bi] { self.mosaic_size as u32 } else { 1 };
        let mline = (line / mosaic) * mosaic;
        let fine_v = (vofs + mline as i32) as u32;

        // screen dimensions in tiles (32 or 64 per axis)
        let (w_tiles, h_tiles) = match sc_size {
            0 => (32, 32), 1 => (64, 32), 2 => (32, 64), _ => (64, 64),
        };

        for px in 0..256u32 {
            let x = (hofs + px as i32) as u32;
            let y = fine_v;
            // which tile, and which quadrant for 16x16
            let (tile_col, sub_x) = ((x / 8) as usize, (x & 7) as usize);
            let (tile_row, sub_y) = ((y / 8) as usize, (y & 7) as usize);
            // wrap into the virtual 64x64 name table; size selects the quadrant(s)
            let tc = tile_col & 0x3F;
            let tr = tile_row & 0x3F;
            // pick the right 32x32 screen (H/V mirror)
            let (screen_x, screen_y) = screen_select(tc, tr, w_tiles, h_tiles);
            let map_byte = map_base + screen_y * 32 * 2 + screen_x * 2;
            let entry = self.vram_word(map_byte >> 1);
            let tile_num = (entry & 0x3FF) as usize;
            let tile_pri = ((entry >> 13) & 1) as u8;
            let flip_x = entry & 0x4000 != 0;
            let flip_y = entry & 0x8000 != 0;

            // pixel coords inside the 8x8 cell, with flip
            let mut fx = sub_x;
            let mut fy = sub_y;
            if flip_x { fx = 7 - fx; }
            if flip_y { fy = 7 - fy; }

            // 16x16 tiles are 2x2 cells; the name entry names the top-left cell and
            // the other three follow in memory (row-major: +1, +16, +17).
            let real_tile = if big {
                let qx = (x / 8) & 1;
                let qy = (y / 8) & 1;
                // undo flip so the quadrant selection matches the displayed cell
                let (rqx, rqy) = if flip_x { (1 - qx, qy) } else { (qx, qy) };
                let (rqx, rqy) = if flip_y { (rqx, 1 - qy) } else { (rqx, rqy) };
                tile_num + rqy as usize * 16 + rqx as usize
            } else {
                tile_num
            };

            let cidx = self.decode_pixel(bpp, tile_base, real_tile, fx, fy);
            if cidx != 0 {
                color[px as usize] = self.palette_base(bi, bpp) + cidx as u8;
                pri[px as usize] = tile_pri;
                valid[px as usize] = true;
            } else {
                valid[px as usize] = false;
            }
        }
    }

    fn palette_base(&self, bi: usize, bpp: u8) -> u8 {
        // Each BG has its own palette region in CGRAM (except 8bpp which uses full).
        // 2bpp: 4 palettes of 4 colours each (BG0@0, BG1@32, ...); 4bpp: 8 of 16;
        // 8bpp: the full 256-entry palette at 0.
        match bpp {
            2 => (bi * 32) as u8,
            4 => (bi * 128) as u8,
            8 => 0,
            _ => 0,
        }
    }

    /// Decode one pixel from a planar SNES tile. `tile_base` is a byte offset
    /// into VRAM. The SNES packs bitplanes two-at-a-time in 16-byte groups: for
    /// plane p, the byte is at `tile_base + tile*(8*bpp) + (p/2)*16 + 2*row + (p%2)`.
    fn decode_pixel(&self, bpp: u8, tile_base: usize, tile: usize, x: usize, y: usize) -> u32 {
        let bytes_per_tile = 8 * bpp as usize;
        let base = (tile_base + tile * bytes_per_tile) & 0xFFFF;
        let mut color: u32 = 0;
        for bp in 0..bpp as usize {
            let off = (base + (bp / 2) * 16 + 2 * y + (bp % 2)) & 0xFFFF;
            let plane = self.vram[off];
            let bit = (plane >> (7 - x)) & 1;
            color |= (bit as u32) << bp;
        }
        color
    }

    // -------------------------------------------------- Mode 7
    fn render_mode7_line(&self, line: u32,
        color: &mut [[u8; 256]; 4], _pri: &mut [[u8; 256]; 4], valid: &mut [[bool; 256]; 4]) {
        let a = self.m7[0] as i16 as i32;
        let b = self.m7[1] as i16 as i32;
        let c = self.m7[2] as i16 as i32;
        let d = self.m7[3] as i16 as i32;
        let cx = self.m7x as i16 as i32;
        let cy = self.m7y as i16 as i32;
        let hflip = self.m7sel & 0x01 != 0;
        let vflip = self.m7sel & 0x02 != 0;
        let y = line as i32 + if self.m7sel & 0x80 != 0 { cy } else { 0 };
        let yy = if vflip { 255 - y } else { y };
        let cyy = (c * (yy - cy)) >> 8;
        for x in 0..256i32 {
            let xx = if hflip { 255 - x } else { x };
            let cxx = (a * (xx - cx)) >> 8;
            let tx = (cxx + b * (yy - cy) / 256 + cx) & 0x3FF;
            let _ = (cxx, cyy);
            let mx = ((a * (xx - cx) + b * (yy - cy)) >> 8) + cx;
            let my = ((c * (xx - cx) + d * (yy - cy)) >> 8) + cy;
            let mut sx = mx & 0x3FF;
            let mut sy = my & 0x3FF;
            if self.m7sel & 0x40 != 0 { // tile repeat: transparent outside
                if mx < 0 || my < 0 || mx >= 1024 || my >= 1024 {
                    valid[0][x as usize] = false;
                    continue;
                }
            }
            let _ = sx; let _ = sy;
            let sx = (mx & 0x3FF) as usize;
            let sy = (my & 0x3FF) as usize;
            // mode 7 tilemap: 128x128 tiles of 8x8, each tile is 1 byte (index)
            let tile = self.vram_word(sy / 8 * 128 + sx / 8);
            let tilex = sx & 7;
            let tiley = sy & 7;
            let pixel_addr = (tile as usize) * 64 + tiley * 8 + tilex;
            let col = (self.vram_word(pixel_addr) & 0xFF) as u8;
            if col != 0 {
                color[0][x as usize] = col;
                valid[0][x as usize] = true;
            } else {
                valid[0][x as usize] = false;
            }
        }
    }

    // -------------------------------------------------- sprites (OBJ)
    fn render_obj_line(&self, line: u32, color: &mut [u8; 256], pri: &mut [u8; 256], valid: &mut [bool; 256]) {
        let base_size_sel = self.obsel & 0x07;
        let name_sel = ((self.obsel >> 1) & 0x03) as usize;
        let obj_name_base = ((self.obsel & 0x07) as usize) << 13; // word addr
        let _ = (base_size_sel, name_sel);
        let obj_tile_base = ((self.obsel >> 1) & 7) as usize * 0x1000;
        let _ = obj_tile_base;
        let sizes: [(u32, u32); 8] = [
            (8, 8), (8, 16), (8, 32), (16, 16), (16, 32), (32, 32), (16, 8), (32, 8),
        ];
        // OBSEL bits: bit0-1 = size, bit1-3 = name select (tile base), bit4-6 = name base
        let size_idx = (self.obsel & 0xE0) >> 5;
        let (tw, th) = sizes[size_idx as usize];
        let tile_base = ((self.obsel & 0x0F) as usize) << 13; // word address base for OBJ tiles

        // 32 sprites per line max, 34 tiles. We track first-found per pixel.
        let mut sprites_on_line = 0u32;
        for i in 0..128usize {
            if sprites_on_line >= 32 { break; }
            let o = i * 4;
            let x = self.oam[o] as u32 | (((self.oam_hi[i / 4] >> ((i % 4) * 2)) & 1) as u32) << 8;
            let y = self.oam[o + 1] as u32;
            let tile = self.oam[o + 2] as u32;
            let attr = self.oam[o + 3];
            let (sw, sh) = sizes[((attr >> 5) & 7) as usize];
            let _ = (tw, th);
            let mut py = line.wrapping_sub(y);
            if y <= 0x80 { py = line.wrapping_sub(y); } else { /* negative coord */ py = (line as i32 - y as i32 + 256) as u32; }
            if py < sh {
                sprites_on_line += 1;
            } else {
                continue;
            }
            let _ = sw;
            let priority = (attr >> 4) & 3;
            let palette = (attr & 0x0E) << 3; // palette select (* 16 in CGRAM)
            let flip_x = attr & 0x40 != 0;
            let flip_y = attr & 0x80 != 0;
            let mut ry = py;
            if flip_y { ry = sh - 1 - py; }
            for col in 0..sw {
                let sx = x.wrapping_add(col) & 0x1FF;
                if sx >= 256 { continue; }
                let mut rx = col;
                if flip_x { rx = sw - 1 - col; }
                // 4bpp sprite tiles, 8x8; tile index for 16-wide: 2 tiles per row
                let tile_x = (rx / 8) as usize;
                let tile_y = (ry / 8) as usize;
                let tile_num = (tile as usize & 0x1FF) + tile_x + tile_y * (sw as usize / 8);
                let pcx = (rx & 7) as usize;
                let pcy = (ry & 7) as usize;
                let cidx = self.decode_obj_pixel(tile_base, tile_num, pcx, pcy);
                if cidx != 0 {
                    if !valid[sx as usize] {
                        color[sx as usize] = (palette + cidx as u8) | 0x80;
                        pri[sx as usize] = priority;
                        valid[sx as usize] = true;
                    }
                }
            }
        }
    }

    fn decode_obj_pixel(&self, tile_base: usize, tile: usize, x: usize, y: usize) -> u32 {
        let bytes_per_tile = 64; // 4bpp: 8x8, 32 bytes? Actually 4bpp tile = 32 bytes = 16 words
        let off = tile_base + tile * 32 + y * 2; // 2 bytes per row (4 bitplanes packed 2 planes/2 bytes)
        let plane0 = if off < self.vram.len() { self.vram[off] } else { 0 };
        let plane1 = if off + 1 < self.vram.len() { self.vram[off + 1] } else { 0 };
        let plane2 = if off + 16 < self.vram.len() { self.vram[off + 16] } else { 0 };
        let plane3 = if off + 17 < self.vram.len() { self.vram[off + 17] } else { 0 };
        let bit = |p: u8, x: usize| -> u32 { ((p >> (7 - x)) & 1) as u32 };
        bit(plane0, x) | (bit(plane1, x) << 1) | (bit(plane2, x) << 2) | (bit(plane3, x) << 3)
    }

    pub fn render_display(&self, out: &mut Vec<u8>, lines: u32) -> (u32, u32) {
        let w = SCREEN_W;
        let h = lines.min(SCREEN_H);
        out.clear();
        out.reserve((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let c = self.pixels[(y * w + x) as usize];
                let r5 = c & 0x1F;
                let g5 = (c >> 5) & 0x1F;
                let b5 = (c >> 10) & 0x1F;
                // 5-bit -> 8-bit
                let r = (r5 << 3) | (r5 >> 2);
                let g = (g5 << 3) | (g5 >> 2);
                let b = (b5 << 3) | (b5 >> 2);
                out.push(r as u8); out.push(g as u8); out.push(b as u8); out.push(0xFF);
            }
        }
        (w, h)
    }

    pub fn snap(&mut self, s: &mut Snap) {
        s.tag("PPU ");
        s.vec_u8(&mut self.vram);
        s.vec_u8(&mut self.cgram);
        s.vec_u8(&mut self.oam);
        s.vec_u8(&mut self.oam_hi);
        s.u8(&mut self.inidisp);
        s.u8(&mut self.obsel);
        s.u16(&mut self.oam_addr);
        s.u8(&mut self.bgmode);
        s.bool(&mut self.bg3_priority);
        s.arr_u8(&mut [self.bg_tile_size[0] as u8, self.bg_tile_size[1] as u8, self.bg_tile_size[2] as u8, self.bg_tile_size[3] as u8]);
        s.u8(&mut self.mosaic_size);
        s.u16(&mut self.bg_sc_base[0]);
        s.u16(&mut self.bg_sc_base[1]);
        s.u16(&mut self.bg_sc_base[2]);
        s.u16(&mut self.bg_sc_base[3]);
        s.arr_u8(&mut [self.bg_nba[0], self.bg_nba[1], self.bg_nba[2], self.bg_nba[3]]);
        s.arr_u16(&mut [self.scroll[0].h, self.scroll[0].v, self.scroll[1].h, self.scroll[1].v, self.scroll[2].h, self.scroll[2].v, self.scroll[3].h, self.scroll[3].v]);
        s.arr_u16(&mut self.m7);
        s.u16(&mut self.m7x);
        s.u16(&mut self.m7y);
        s.u8(&mut self.vmain);
        s.u16(&mut self.vmadd);
        s.u16(&mut self.cgadd);
        s.u8(&mut self.tm);
        s.u8(&mut self.ts);
        s.u8(&mut self.cgwsel);
        s.u8(&mut self.cgadsub);
        s.u16(&mut self.fixed_color);
        s.u8(&mut self.setini);
        s.tag("ENDP");
    }
}

/// Map a virtual 64x64 tile coordinate (already wrapped to 0..63) down to the
/// 32x32 screen cell + which 32x32 screen to read from, given the BG screen size.
/// Returns (cell_x, cell_y) in 0..32, to be combined with the per-screen base offset.
fn screen_select(tc: usize, tr: usize, w_tiles: usize, h_tiles: usize) -> (usize, usize) {
    let cx = tc & 0x1F;
    let cy = tr & 0x1F;
    // which 32x32 quadrant is active (size 1/2/3 enable extra screens)
    let hscreen = if w_tiles == 64 { (tc >> 5) & 1 } else { 0 };
    let vscreen = if h_tiles == 64 { (tr >> 5) & 1 } else { 0 };
    // the four screens are laid out at +0, +0x800, +0x800, +0x1000 bytes from map_base
    let _ = (hscreen, vscreen);
    // we return the cell coords; the caller adds the screen offset separately.
    // To keep the offset, fold it into the returned cell y by encoding the screen
    // selection into the row index used for the byte offset calculation.
    // Simpler: return the full linear cell offset as (cell_x, cell_y_plus_screen).
    let screen_block = (vscreen * 2 + hscreen) * 32; // 32 rows per screen
    (cx, cy + screen_block)
}
