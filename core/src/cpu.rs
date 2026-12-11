//! Ricoh 5A22 CPU: a full WDC 65C816S core (24-bit address, 8/16-bit registers,
//! native + emulation modes, all addressing modes and the complete instruction
//! set) plus the 5A22 hardware registers (multiplication/division units, WAI/STP).
//!
//! The bus tracks master-clock cycles: every `read`/`write` adds the access's
//! region speed (fast/slow/xslow) to `bus.cycles`, so instruction timing falls
//! out of the actual memory accesses; the CPU only adds page-cross and a few
//! internal cycles explicitly.

use crate::bus::Bus;
use crate::state::Snap;

// Processor status flags (P register). Bit 4 (B) is not stored in `p` — it is
// only ever set in the value pushed to the stack in emulation mode.
pub const FLAG_C: u8 = 1 << 0;
pub const FLAG_Z: u8 = 1 << 1;
pub const FLAG_I: u8 = 1 << 2;
pub const FLAG_D: u8 = 1 << 3;
pub const FLAG_X: u8 = 1 << 4; // index size: 1 = 8-bit
pub const FLAG_M: u8 = 1 << 5; // memory/acc size: 1 = 8-bit
pub const FLAG_V: u8 = 1 << 6;
pub const FLAG_N: u8 = 1 << 7;

#[derive(Debug, Clone)]
pub struct Cpu {
    pub a: u16, // accumulator (low = A, high = B in 8-bit mode)
    pub x: u16,
    pub y: u16,
    pub sp: u16,
    pub pc: u16,
    pub k: u8,  // program bank register (K/PBR)
    pub db: u8, // data bank register (DBR)
    pub d: u16, // direct page register
    pub p: u8,  // status flags (no B bit)
    pub e: bool, // emulation flag
    pub instructions: u64,
    pub stopped: bool, // STP
    pub waiting: bool, // WAI
    pub nmi_pending: bool,
    pub irq_pending: bool,
}

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Cpu {
    pub fn new() -> Self {
        Cpu {
            a: 0, x: 0, y: 0, sp: 0, pc: 0, k: 0, db: 0, d: 0,
            p: FLAG_I | FLAG_M | FLAG_X, e: true, instructions: 0,
            stopped: false, waiting: false, nmi_pending: false, irq_pending: false,
        }
    }

    pub fn reset(&mut self, bus: &mut Bus) {
        self.e = true;
        self.p = FLAG_I | FLAG_M | FLAG_X;
        self.d = 0;
        self.db = 0;
        self.k = 0;
        self.sp = 0x0100;
        self.x = 0;
        self.y = 0;
        self.a = 0;
        self.stopped = false;
        self.waiting = false;
        let vec = bus.read16_reset(0xFFFC);
        self.pc = vec;
        bus.add_cycles(8);
    }

    // -------------------------------------------------- mode helpers
    #[inline]
    fn m8(&self) -> bool {
        self.p & FLAG_M != 0 || self.e
    }
    #[inline]
    fn x8(&self) -> bool {
        self.p & FLAG_X != 0 || self.e
    }
    #[inline]
    fn al(&self) -> u8 {
        self.a as u8
    }
    #[inline]
    fn set_al(&mut self, v: u8) {
        self.a = (self.a & 0xFF00) | v as u16;
    }
    #[inline]
    fn x_val(&self) -> u16 {
        if self.x8() { self.x & 0xFF } else { self.x }
    }
    #[inline]
    fn y_val(&self) -> u16 {
        if self.x8() { self.y & 0xFF } else { self.y }
    }
    #[inline]
    fn set_x(&mut self, v: u16) {
        self.x = if self.x8() { v & 0xFF } else { v };
    }
    #[inline]
    fn set_y(&mut self, v: u16) {
        self.y = if self.x8() { v & 0xFF } else { v };
    }
    #[inline]
    fn a_val(&self) -> u16 {
        if self.m8() { self.a & 0xFF } else { self.a }
    }
    #[inline]
    fn store_a(&self, v: u16) -> u16 {
        if self.m8() { (self.a & 0xFF00) | (v & 0xFF) } else { v }
    }

    // -------------------------------------------------- memory access (bus adds cycles)
    #[inline]
    fn rd8(&mut self, bus: &mut Bus, addr: u32) -> u8 {
        bus.read(addr)
    }
    #[inline]
    fn rd16(&mut self, bus: &mut Bus, addr: u32) -> u16 {
        let lo = bus.read(addr) as u16;
        let hi = bus.read(addr.wrapping_add(1)) as u16;
        lo | (hi << 8)
    }
    #[inline]
    fn rd24(&mut self, bus: &mut Bus, addr: u32) -> u32 {
        let lo = bus.read(addr) as u32;
        let mid = bus.read(addr.wrapping_add(1)) as u32;
        let hi = bus.read(addr.wrapping_add(2)) as u32;
        lo | (mid << 8) | (hi << 16)
    }
    #[inline]
    fn wr8(&mut self, bus: &mut Bus, addr: u32, v: u8) {
        bus.write(addr, v);
    }
    #[inline]
    fn wr16(&mut self, bus: &mut Bus, addr: u32, v: u16) {
        bus.write(addr, v as u8);
        bus.write(addr.wrapping_add(1), (v >> 8) as u8);
    }
    #[inline]
    fn rd_m(&mut self, bus: &mut Bus, addr: u32) -> u16 {
        if self.m8() { self.rd8(bus, addr) as u16 } else { self.rd16(bus, addr) }
    }
    #[inline]
    fn wr_m(&mut self, bus: &mut Bus, addr: u32, v: u16) {
        if self.m8() { self.wr8(bus, addr, v as u8); } else { self.wr16(bus, addr, v); }
    }
    #[inline]
    fn rd_idx(&mut self, bus: &mut Bus, ea: u32) -> u16 {
        if self.x8() { self.rd8(bus, ea) as u16 } else { self.rd16(bus, ea) }
    }
    #[inline]
    fn wr_idx(&mut self, bus: &mut Bus, ea: u32, v: u16) {
        if self.x8() { self.wr8(bus, ea, v as u8); } else { self.wr16(bus, ea, v); }
    }

    // fetch operand from the PC stream (K bank)
    #[inline]
    fn fetch8(&mut self, bus: &mut Bus) -> u8 {
        let v = bus.read((self.k as u32) << 16 | self.pc as u32);
        self.pc = self.pc.wrapping_add(1);
        v
    }
    #[inline]
    fn fetch16(&mut self, bus: &mut Bus) -> u16 {
        let lo = self.fetch8(bus) as u16;
        let hi = self.fetch8(bus) as u16;
        lo | (hi << 8)
    }
    #[inline]
    fn fetch24(&mut self, bus: &mut Bus) -> u32 {
        let lo = self.fetch8(bus) as u32;
        let mid = self.fetch8(bus) as u32;
        let hi = self.fetch8(bus) as u32;
        lo | (mid << 8) | (hi << 16)
    }
    fn fetch_m(&mut self, bus: &mut Bus) -> u16 {
        if self.m8() { self.fetch8(bus) as u16 } else { self.fetch16(bus) }
    }
    fn fetch_idx(&mut self, bus: &mut Bus) -> u16 {
        if self.x8() { self.fetch8(bus) as u16 } else { self.fetch16(bus) }
    }

    // -------------------------------------------------- stack (bank 00)
    #[inline]
    fn push8(&mut self, bus: &mut Bus, v: u8) {
        bus.write(0x00_0000 | self.sp as u32, v);
        self.sp = self.sp.wrapping_sub(1);
    }
    #[inline]
    fn pop8(&mut self, bus: &mut Bus) -> u8 {
        self.sp = self.sp.wrapping_add(1);
        bus.read(0x00_0000 | self.sp as u32)
    }
    fn push16(&mut self, bus: &mut Bus, v: u16) {
        self.push8(bus, (v >> 8) as u8);
        self.push8(bus, v as u8);
    }
    fn pop16(&mut self, bus: &mut Bus) -> u16 {
        let lo = self.pop8(bus) as u16;
        let hi = self.pop8(bus) as u16;
        lo | (hi << 8)
    }

    // -------------------------------------------------- flag helpers
    #[inline]
    fn set_nz8(&mut self, v: u8) {
        self.p &= !(FLAG_N | FLAG_Z);
        if v == 0 { self.p |= FLAG_Z; }
        if v & 0x80 != 0 { self.p |= FLAG_N; }
    }
    #[inline]
    fn set_nz16(&mut self, v: u16) {
        self.p &= !(FLAG_N | FLAG_Z);
        if v == 0 { self.p |= FLAG_Z; }
        if v & 0x8000 != 0 { self.p |= FLAG_N; }
    }
    fn set_nz_m(&mut self, v: u16) {
        if self.m8() { self.set_nz8(v as u8); } else { self.set_nz16(v); }
    }
    fn set_nz_idx(&mut self, v: u16) {
        if self.x8() { self.set_nz8(v as u8); } else { self.set_nz16(v); }
    }
    #[inline]
    fn set_flag(&mut self, f: u8, on: bool) {
        if on { self.p |= f; } else { self.p &= !f; }
    }
    #[inline]
    fn carry(&self) -> bool { self.p & FLAG_C != 0 }

    fn branch(&mut self, bus: &mut Bus, take: bool) {
        let off = self.fetch8(bus) as i8 as i16;
        if take {
            let new_pc = (self.pc as i32 + off as i32) as u16;
            if (new_pc & 0xFF00) != (self.pc & 0xFF00) { bus.add_cycles(1); }
            self.pc = new_pc;
            bus.add_cycles(1);
        }
    }
    fn branch16(&mut self, bus: &mut Bus, take: bool) {
        let off = self.fetch16(bus) as i16;
        if take {
            // fetch16 already advanced PC past the 2-byte operand, so PC is now
            // the address of the next instruction; the relative target is PC + off.
            self.pc = (self.pc as i32 + off as i32) as u16;
            bus.add_cycles(1);
        }
    }

    // -------------------------------------------------- addressing modes
    fn am_dp(&mut self, bus: &mut Bus) -> u32 {
        let off = self.fetch8(bus) as u16;
        self.d.wrapping_add(off) as u32
    }
    fn am_dp_x(&mut self, bus: &mut Bus) -> u32 {
        let off = self.fetch8(bus) as u16;
        self.d.wrapping_add(off).wrapping_add(self.x_val()) as u32
    }
    fn am_dp_y(&mut self, bus: &mut Bus) -> u32 {
        let off = self.fetch8(bus) as u16;
        self.d.wrapping_add(off).wrapping_add(self.y_val()) as u32
    }
    fn am_abs(&mut self, bus: &mut Bus) -> u32 {
        let a = self.fetch16(bus);
        (self.db as u32) << 16 | a as u32
    }
    fn am_abs_long(&mut self, bus: &mut Bus) -> u32 {
        self.fetch24(bus)
    }
    fn am_abs_x(&mut self, bus: &mut Bus) -> (u32, bool) {
        let a = self.fetch16(bus) as u32;
        let base = (self.db as u32) << 16 | a;
        let eff = base.wrapping_add(self.x_val() as u32);
        // page-cross: the high byte of the 16-bit in-bank address changed
        let cross = ((eff ^ base) & 0xFF00) != 0;
        (eff, cross)
    }
    fn am_abs_y(&mut self, bus: &mut Bus) -> (u32, bool) {
        let a = self.fetch16(bus) as u32;
        let base = (self.db as u32) << 16 | a;
        let eff = base.wrapping_add(self.y_val() as u32);
        let cross = ((eff ^ base) & 0xFF00) != 0;
        (eff, cross)
    }
    fn am_abs_long_x(&mut self, bus: &mut Bus) -> u32 {
        let a = self.fetch24(bus);
        a.wrapping_add(self.x_val() as u32)
    }
    fn am_sr(&mut self, bus: &mut Bus) -> u32 {
        let off = self.fetch8(bus) as u16;
        self.sp.wrapping_add(off) as u32
    }
    fn am_dp_ind_x(&mut self, bus: &mut Bus) -> u32 {
        // (dp,X): pointer at (D+off+X) bank 00; target in DB.
        let off = self.fetch8(bus) as u16;
        let ptr = self.d.wrapping_add(off).wrapping_add(self.x_val());
        let lo = bus.read(ptr as u32) as u16;
        let hi = bus.read(ptr.wrapping_add(1) as u32) as u16;
        (self.db as u32) << 16 | (lo | (hi << 8)) as u32
    }
    fn am_dp_ind(&mut self, bus: &mut Bus) -> u32 {
        // (dp): pointer at (D+off) bank 00; target in DB.
        let off = self.fetch8(bus) as u16;
        let ptr = self.d.wrapping_add(off);
        let lo = bus.read(ptr as u32) as u16;
        let hi = bus.read(ptr.wrapping_add(1) as u32) as u16;
        (self.db as u32) << 16 | (lo | (hi << 8)) as u32
    }
    fn am_dp_ind_y(&mut self, bus: &mut Bus) -> (u32, bool) {
        // (dp),Y
        let off = self.fetch8(bus) as u16;
        let ptr = self.d.wrapping_add(off);
        let lo = bus.read(ptr as u32) as u16;
        let hi = bus.read(ptr.wrapping_add(1) as u32) as u16;
        let base = lo | (hi << 8);
        let eff = ((self.db as u32) << 16 | base as u32).wrapping_add(self.y_val() as u32);
        let cross = ((eff ^ base as u32) & 0xFF00) != 0;
        (eff, cross)
    }
    fn am_dp_ind_long(&mut self, bus: &mut Bus) -> u32 {
        // [dp]: 24-bit pointer at (D+off) bank 00.
        let off = self.fetch8(bus) as u16;
        let ptr = self.d.wrapping_add(off);
        self.rd24(bus, ptr as u32)
    }
    fn am_dp_ind_long_y(&mut self, bus: &mut Bus) -> u32 {
        // [dp],Y
        let off = self.fetch8(bus) as u16;
        let ptr = self.d.wrapping_add(off);
        let base = self.rd24(bus, ptr as u32);
        base.wrapping_add(self.y_val() as u32)
    }
    fn am_sr_ind_y(&mut self, bus: &mut Bus) -> (u32, bool) {
        // (sr,S),Y
        let off = self.fetch8(bus) as u16;
        let ptr = self.sp.wrapping_add(off);
        let lo = bus.read(ptr as u32) as u16;
        let hi = bus.read(ptr.wrapping_add(1) as u32) as u16;
        let base = lo | (hi << 8);
        let eff = ((self.db as u32) << 16 | base as u32).wrapping_add(self.y_val() as u32);
        let cross = ((eff ^ base as u32) & 0xFF00) != 0;
        (eff, cross)
    }

    fn pcross(&mut self, bus: &mut Bus, c: bool) {
        if c { bus.add_cycles(1); }
    }

    // -------------------------------------------------- arithmetic
    fn adc(&mut self, bus: &mut Bus, ea: u32) {
        let m = self.rd_m(bus, ea);
        if self.m8() { self.adc8(m as u8); } else { self.adc16(m); }
    }
    fn adc_imm(&mut self, v: u16) {
        if self.m8() { self.adc8(v as u8); } else { self.adc16(v); }
    }
    fn adc8(&mut self, m: u8) {
        let a = self.al() as u16;
        let c: u16 = if self.carry() { 1 } else { 0 };
        if self.p & FLAG_D != 0 {
            let lo = (a & 0x0F) + (m as u16 & 0x0F) + c;
            let hi = (a >> 4) + (m as u16 >> 4);
            let mut res = (hi as i32) * 16 + lo as i32;
            if lo > 9 { res += 6; }
            let r8 = (res & 0xFF) as u8;
            self.set_flag(FLAG_V, ((a ^ m as u16) & (a ^ r8 as u16) & 0x80) != 0);
            self.set_flag(FLAG_C, res > 0x99);
            self.set_nz8(r8);
            self.set_al(r8);
        } else {
            let sum = a + m as u16 + c;
            let r = sum as u8;
            self.set_flag(FLAG_C, sum > 0xFF);
            self.set_flag(FLAG_V, ((!(a ^ m as u16) & (a ^ sum) & 0x80) != 0));
            self.set_nz8(r);
            self.set_al(r);
        }
    }
    fn adc16(&mut self, m: u16) {
        let a = self.a;
        let c: u16 = if self.carry() { 1 } else { 0 };
        if self.p & FLAG_D != 0 {
            let lo = (a & 0x0F) + (m & 0x0F) + c;
            let hi = (a >> 4) + (m >> 4);
            let mut res = (hi as i32) * 16 + lo as i32;
            if lo > 9 { res += 6; }
            let r = (res & 0xFFFF) as u16;
            self.set_flag(FLAG_V, ((!(a ^ m) & (a ^ r) & 0x8000) != 0));
            self.set_flag(FLAG_C, res > 0x999);
            self.set_nz16(r);
            self.a = r;
        } else {
            let sum = a as u32 + m as u32 + c as u32;
            let r = sum as u16;
            self.set_flag(FLAG_C, sum > 0xFFFF);
            self.set_flag(FLAG_V, ((!(a ^ m) & (a ^ sum as u16) & 0x8000) != 0));
            self.set_nz16(r);
            self.a = r;
        }
    }
    fn sbc(&mut self, bus: &mut Bus, ea: u32) {
        let m = self.rd_m(bus, ea);
        if self.m8() { self.sbc8(m as u8); } else { self.sbc16(m); }
    }
    fn sbc_imm(&mut self, v: u16) {
        if self.m8() { self.sbc8(v as u8); } else { self.sbc16(v); }
    }
    fn sbc8(&mut self, m: u8) {
        let a = self.al() as u16;
        let c: u16 = if self.carry() { 0 } else { 1 };
        if self.p & FLAG_D != 0 {
            let lo = (a & 0x0F).wrapping_sub(m as u16 & 0x0F).wrapping_sub(c);
            let mut hi = (a >> 4).wrapping_sub(m as u16 >> 4);
            if (lo & 0x10) != 0 { hi = hi.wrapping_sub(1); }
            let mut res = ((hi as i32) << 4) + ((lo as i32) & 0x0F);
            if res < 0 { res += 0x100; }
            if res > 0x99 { res -= 0x60; }
            let r8 = (res & 0xFF) as u8;
            self.set_flag(FLAG_V, ((a ^ m as u16) & (a ^ r8 as u16) & 0x80) != 0);
            self.set_flag(FLAG_C, (a as i32 - m as i32 - c as i32) >= 0);
            self.set_nz8(r8);
            self.set_al(r8);
        } else {
            let diff = a as i32 - m as i32 - c as i32;
            let r = diff as u8;
            self.set_flag(FLAG_C, diff >= 0);
            self.set_flag(FLAG_V, ((a ^ m as u16) & (a ^ r as u16) & 0x80) != 0);
            self.set_nz8(r);
            self.set_al(r);
        }
    }
    fn sbc16(&mut self, m: u16) {
        let a = self.a;
        let c = if self.carry() { 0 } else { 1 };
        let diff = a as i32 - m as i32 - c as i32;
        let r = diff as u16;
        self.set_flag(FLAG_C, diff >= 0);
        self.set_flag(FLAG_V, ((a ^ m) & (a ^ r) & 0x8000) != 0);
        self.set_nz16(r);
        self.a = r;
    }

    fn cmp_m(&mut self, bus: &mut Bus, ea: u32) {
        let m = self.rd_m(bus, ea);
        if self.m8() { let al = self.al(); self.cmp8(al, m as u8); } else { let aa = self.a; self.cmp16(aa, m); }
    }
    fn cmp8(&mut self, a: u8, m: u8) {
        let d = a as i32 - m as i32;
        self.set_flag(FLAG_C, d >= 0);
        self.set_nz8(d as u8);
    }
    fn cmp16(&mut self, a: u16, m: u16) {
        let d = a as i32 - m as i32;
        self.set_flag(FLAG_C, d >= 0);
        self.set_nz16(d as u16);
    }
    fn cmp_idx(&mut self, a: u16, m: u16) {
        if self.x8() { self.cmp8(a as u8, m as u8); } else { self.cmp16(a, m); }
    }

    // read-modify-write helpers (size by M)
    fn rmw(&mut self, bus: &mut Bus, ea: u32, f: impl Fn(&mut Cpu, u16) -> u16) {
        if self.m8() {
            let v = self.rd8(bus, ea) as u16;
            bus.add_cycles(1); // extra dummy read cycle for RMW
            let r = f(self, v);
            self.wr8(bus, ea, r as u8);
        } else {
            let v = self.rd16(bus, ea);
            bus.add_cycles(1);
            let r = f(self, v);
            self.wr16(bus, ea, r);
        }
    }

    fn asl_v(&mut self, v: u16) -> u16 {
        if self.m8() {
            self.set_flag(FLAG_C, v & 0x80 != 0);
            let r = (v << 1) & 0xFF;
            self.set_nz8(r as u8);
            r
        } else {
            self.set_flag(FLAG_C, v & 0x8000 != 0);
            let r = v << 1;
            self.set_nz16(r);
            r
        }
    }
    fn lsr_v(&mut self, v: u16) -> u16 {
        if self.m8() {
            self.set_flag(FLAG_C, v & 1 != 0);
            let r = v >> 1;
            self.set_nz8(r as u8);
            r
        } else {
            self.set_flag(FLAG_C, v & 1 != 0);
            let r = v >> 1;
            self.set_nz16(r);
            r
        }
    }
    fn rol_v(&mut self, v: u16) -> u16 {
        let c = if self.carry() { 1 } else { 0 };
        if self.m8() {
            self.set_flag(FLAG_C, v & 0x80 != 0);
            let r = ((v << 1) | c) & 0xFF;
            self.set_nz8(r as u8);
            r
        } else {
            self.set_flag(FLAG_C, v & 0x8000 != 0);
            let r = (v << 1) | c;
            self.set_nz16(r);
            r
        }
    }
    fn ror_v(&mut self, v: u16) -> u16 {
        let c = if self.carry() { 0x80 } else { 0 };
        if self.m8() {
            self.set_flag(FLAG_C, v & 1 != 0);
            let r = ((v >> 1) | c) & 0xFF;
            self.set_nz8(r as u8);
            r
        } else {
            let c16 = if self.carry() { 0x8000 } else { 0 };
            self.set_flag(FLAG_C, v & 1 != 0);
            let r = (v >> 1) | c16;
            self.set_nz16(r);
            r
        }
    }
    fn inc_v(&mut self, v: u16) -> u16 {
        if self.m8() { let r = (v as u8).wrapping_add(1); self.set_nz8(r); r as u16 }
        else { let r = v.wrapping_add(1); self.set_nz16(r); r }
    }
    fn dec_v(&mut self, v: u16) -> u16 {
        if self.m8() { let r = (v as u8).wrapping_sub(1); self.set_nz8(r); r as u16 }
        else { let r = v.wrapping_sub(1); self.set_nz16(r); r }
    }

    // accumulator-mode shifts
    fn asl_a(&mut self) {
        if self.m8() {
            let v = self.al();
            self.set_flag(FLAG_C, v & 0x80 != 0);
            self.set_al(v << 1);
            let al = self.al(); self.set_nz8(al);
        } else {
            self.set_flag(FLAG_C, self.a & 0x8000 != 0);
            self.a <<= 1;
            let a = self.a; self.set_nz16(a);
        }
    }
    fn lsr_a(&mut self) {
        if self.m8() {
            let v = self.al();
            self.set_flag(FLAG_C, v & 1 != 0);
            self.set_al(v >> 1);
            let al = self.al(); self.set_nz8(al);
        } else {
            self.set_flag(FLAG_C, self.a & 1 != 0);
            self.a >>= 1;
            let a = self.a; self.set_nz16(a);
        }
    }
    fn rol_a(&mut self) {
        let carry = self.carry();
        if self.m8() {
            let v = self.al();
            self.set_flag(FLAG_C, v & 0x80 != 0);
            self.set_al((v << 1) | carry as u8);
            let al = self.al(); self.set_nz8(al);
        } else {
            self.set_flag(FLAG_C, self.a & 0x8000 != 0);
            self.a = (self.a << 1) | carry as u16;
            let a = self.a; self.set_nz16(a);
        }
    }
    fn ror_a(&mut self) {
        if self.m8() {
            let v = self.al();
            let c: u8 = if self.carry() { 0x80 } else { 0 };
            self.set_flag(FLAG_C, v & 1 != 0);
            self.set_al((v >> 1) | c);
            let al = self.al(); self.set_nz8(al);
        } else {
            let c: u16 = if self.carry() { 0x8000 } else { 0 };
            self.set_flag(FLAG_C, self.a & 1 != 0);
            self.a = (self.a >> 1) | c;
            let a = self.a; self.set_nz16(a);
        }
    }
    fn inc_a(&mut self) {
        if self.m8() { self.set_al(self.al().wrapping_add(1)); let al = self.al(); self.set_nz8(al); }
        else { self.a = self.a.wrapping_add(1); let a = self.a; self.set_nz16(a); }
    }
    fn dec_a(&mut self) {
        if self.m8() { self.set_al(self.al().wrapping_sub(1)); let al = self.al(); self.set_nz8(al); }
        else { self.a = self.a.wrapping_sub(1); let a = self.a; self.set_nz16(a); }
    }

    fn bit_m(&mut self, bus: &mut Bus, ea: u32) {
        let m = self.rd_m(bus, ea);
        if self.m8() {
            let v = self.al() & m as u8;
            self.set_nz8(v);
            self.set_flag(FLAG_V, m as u8 & 0x40 != 0);
        } else {
            let v = self.a & m;
            self.set_nz16(v);
            self.set_flag(FLAG_V, m & 0x4000 != 0);
        }
    }
    fn bit_imm(&mut self, v: u16) {
        let r = self.a_val() & v;
        self.set_nz_m(r);
    }
    fn trb_m(&mut self, bus: &mut Bus, ea: u32) {
        if self.m8() {
            let m = self.rd8(bus, ea);
            self.set_nz8(self.al() & m);
            self.wr8(bus, ea, m & !self.al());
        } else {
            let m = self.rd16(bus, ea);
            self.set_nz16(self.a & m);
            self.wr16(bus, ea, m & !self.a);
        }
    }
    fn tsb_m(&mut self, bus: &mut Bus, ea: u32) {
        if self.m8() {
            let m = self.rd8(bus, ea);
            self.set_nz8(self.al() & m);
            self.wr8(bus, ea, m | self.al());
        } else {
            let m = self.rd16(bus, ea);
            self.set_nz16(self.a & m);
            self.wr16(bus, ea, m | self.a);
        }
    }

    fn and_v(&mut self, v: u16) {
        self.a = self.store_a(self.a_val() & v);
        let av = self.a_val(); self.set_nz_m(av);
    }
    fn ora_v(&mut self, v: u16) {
        self.a = self.store_a(self.a_val() | v);
        let av = self.a_val(); self.set_nz_m(av);
    }
    fn eor_v(&mut self, v: u16) {
        self.a = self.store_a(self.a_val() ^ v);
        let av = self.a_val(); self.set_nz_m(av);
    }

    fn block_move(&mut self, bus: &mut Bus, mvp: bool) {
        // Operand order in the stream is dstbank, srcbank. A = count-1, X = source
        // index, Y = destination index. Transfers A+1 bytes in one instruction,
        // one byte per 7 master cycles, then leaves DB = dstbank.
        let dst = self.fetch8(bus);
        let src = self.fetch8(bus);
        loop {
            let s = (src as u32) << 16 | self.x as u32;
            let d = (dst as u32) << 16 | self.y as u32;
            let v = bus.read(s);
            bus.write(d, v);
            if mvp {
                self.x = self.x.wrapping_sub(1);
                self.y = self.y.wrapping_sub(1);
            } else {
                self.x = self.x.wrapping_add(1);
                self.y = self.y.wrapping_add(1);
            }
            bus.add_cycles(7);
            if self.a == 0 {
                break; // A=0 meant this was the (A+1)th and final byte
            }
            self.a = self.a.wrapping_sub(1);
        }
        self.db = dst;
    }

    // -------------------------------------------------- interrupts
    fn push_native(&mut self, bus: &mut Bus) {
        self.push8(bus, self.k);
        self.push8(bus, (self.pc >> 8) as u8);
        self.push8(bus, self.pc as u8);
    }
    fn push_emu(&mut self, bus: &mut Bus) {
        self.push8(bus, (self.pc >> 8) as u8);
        self.push8(bus, self.pc as u8);
    }

    fn do_nmi(&mut self, bus: &mut Bus) {
        bus.add_cycles(7);
        if self.e { self.push_emu(bus); self.push8(bus, self.p | FLAG_M | FLAG_X); }
        else { self.push_native(bus); self.push8(bus, self.p); }
        self.set_flag(FLAG_D, false);
        self.set_flag(FLAG_I, true);
        self.pc = bus.read16_reset(0xFFEA);
        self.k = 0;
    }
    fn do_irq(&mut self, bus: &mut Bus, brk: bool) {
        bus.add_cycles(7);
        if self.e {
            self.push_emu(bus);
            self.push8(bus, (self.p | FLAG_M | FLAG_X) & !0x10 | if brk { 0x10 } else { 0 });
        } else {
            self.push_native(bus);
            self.push8(bus, self.p);
        }
        self.set_flag(FLAG_D, false);
        self.set_flag(FLAG_I, true);
        self.pc = bus.read16_reset(0xFFEE);
        self.k = 0;
    }
    fn do_cop(&mut self, bus: &mut Bus) {
        bus.add_cycles(7);
        if self.e { self.push_emu(bus); self.push8(bus, self.p | FLAG_M | FLAG_X | 0x10); }
        else { self.push_native(bus); self.push8(bus, self.p); }
        self.set_flag(FLAG_D, false);
        self.set_flag(FLAG_I, true);
        self.pc = bus.read16_reset(0xFFF4);
        self.k = 0;
    }

    fn sep(&mut self, m: u8) {
        // SEP can set any flag bit, including M (0x20) and X (0x10).
        self.p |= m;
        if self.e { self.p |= FLAG_M | FLAG_X; }
        if self.p & FLAG_X != 0 { self.x &= 0xFF; self.y &= 0xFF; }
    }
    fn rep(&mut self, m: u8) {
        // REP can clear any flag bit, including M and X.
        self.p &= !m;
        if self.e { self.p |= FLAG_M | FLAG_X; }
    }
    fn set_p_from(&mut self, v: u8) {
        // In native mode PLP/RTI restore M and X from the stack; in emulation mode
        // M and X are hardwired to 1.
        self.p = if self.e { v | FLAG_M | FLAG_X } else { v };
    }

    // -------------------------------------------------- step
    pub fn step(&mut self, bus: &mut Bus) {
        if self.stopped { bus.add_cycles(6); return; }
        if self.waiting {
            bus.add_cycles(6);
            if self.nmi_pending || (self.irq_pending && self.p & FLAG_I == 0) {
                self.waiting = false;
                if self.nmi_pending { self.nmi_pending = false; self.do_nmi(bus); return; }
                self.irq_pending = false; self.do_irq(bus, false); return;
            }
            return;
        }
        if self.nmi_pending { self.nmi_pending = false; self.do_nmi(bus); return; }
        if self.irq_pending && self.p & FLAG_I == 0 { self.irq_pending = false; self.do_irq(bus, false); return; }

        self.instructions += 1;
        let op = self.fetch8(bus);
        self.exec(bus, op);
    }

    fn exec(&mut self, bus: &mut Bus, op: u8) {
        match op {
            // ===== Row 0 =====
            0x00 => { self.fetch8(bus); self.do_irq(bus, true); } // BRK
            0x01 => { let ea = self.am_dp_ind_x(bus); let v = self.rd_m(bus, ea); self.ora_v(v); }
            0x02 => { self.fetch8(bus); self.do_cop(bus); }      // COP
            0x03 => { let ea = self.am_sr(bus); let v = self.rd_m(bus, ea); self.ora_v(v); }
            0x04 => { let ea = self.am_dp(bus); self.tsb_m(bus, ea); }
            0x05 => { let ea = self.am_dp(bus); let v = self.rd_m(bus, ea); self.ora_v(v); }
            0x06 => { let ea = self.am_dp(bus); self.rmw(bus, ea, |c, v| c.asl_v(v)); }
            0x07 => { let ea = self.am_dp_ind_long(bus); let v = self.rd_m(bus, ea); self.ora_v(v); }
            0x08 => { let mut p = self.p | FLAG_M | FLAG_X; if self.e { p |= 0x10; } self.push8(bus, p); } // PHP
            0x09 => { let v = self.fetch_m(bus); self.ora_v(v); }
            0x0A => self.asl_a(),
            0x0B => { self.push8(bus, (self.d >> 8) as u8); self.push8(bus, self.d as u8); } // PHD
            0x0C => { let ea = self.am_abs(bus); self.tsb_m(bus, ea); }
            0x0D => { let ea = self.am_abs(bus); let v = self.rd_m(bus, ea); self.ora_v(v); }
            0x0E => { let ea = self.am_abs(bus); self.rmw(bus, ea, |c, v| c.asl_v(v)); }
            0x0F => { let ea = self.am_abs_long(bus); let v = self.rd_m(bus, ea); self.ora_v(v); }

            // ===== Row 1 =====
            0x10 => self.branch(bus, self.p & FLAG_N == 0), // BPL
            0x11 => { let (ea, c) = self.am_dp_ind_y(bus); self.pcross(bus, c); let v = self.rd_m(bus, ea); self.ora_v(v); }
            0x12 => { let ea = self.am_dp_ind(bus); let v = self.rd_m(bus, ea); self.ora_v(v); }
            0x13 => { let (ea, c) = self.am_sr_ind_y(bus); self.pcross(bus, c); let v = self.rd_m(bus, ea); self.ora_v(v); }
            0x14 => { let ea = self.am_dp(bus); self.trb_m(bus, ea); }
            0x15 => { let ea = self.am_dp_x(bus); let v = self.rd_m(bus, ea); self.ora_v(v); }
            0x16 => { let ea = self.am_dp_x(bus); self.rmw(bus, ea, |c, v| c.asl_v(v)); }
            0x17 => { let ea = self.am_dp_ind_long_y(bus); let v = self.rd_m(bus, ea); self.ora_v(v); }
            0x18 => self.set_flag(FLAG_C, false), // CLC
            0x19 => { let (ea, c) = self.am_abs_y(bus); self.pcross(bus, c); let v = self.rd_m(bus, ea); self.ora_v(v); }
            0x1A => self.inc_a(), // INA
            0x1B => { // TCS: stack pointer is 16-bit in native, 8-bit (page 01) in emulation.
                self.sp = if self.e { (self.a & 0xFF) | 0x0100 } else { self.a };
            }
            0x1C => { let ea = self.am_abs(bus); self.trb_m(bus, ea); }
            0x1D => { let (ea, c) = self.am_abs_x(bus); self.pcross(bus, c); let v = self.rd_m(bus, ea); self.ora_v(v); }
            0x1E => { let (ea, _) = self.am_abs_x(bus); self.rmw(bus, ea, |c, v| c.asl_v(v)); }
            0x1F => { let ea = self.am_abs_long_x(bus); let v = self.rd_m(bus, ea); self.ora_v(v); }

            // ===== Row 2 =====
            0x20 => { // JSR abs
                let a = self.fetch16(bus);
                let ret = self.pc.wrapping_sub(1);
                self.push8(bus, (ret >> 8) as u8);
                self.push8(bus, ret as u8);
                self.pc = a;
            }
            0x21 => { let ea = self.am_dp_ind_x(bus); let v = self.rd_m(bus, ea); self.and_v(v); }
            0x22 => { // JSL abs long
                let a = self.fetch24(bus);
                let ret = self.pc.wrapping_sub(1);
                self.push8(bus, self.k);
                self.push8(bus, (ret >> 8) as u8);
                self.push8(bus, ret as u8);
                self.pc = a as u16; self.k = (a >> 16) as u8;
            }
            0x23 => { let ea = self.am_sr(bus); let v = self.rd_m(bus, ea); self.and_v(v); }
            0x24 => { let ea = self.am_dp(bus); self.bit_m(bus, ea); }
            0x25 => { let ea = self.am_dp(bus); let v = self.rd_m(bus, ea); self.and_v(v); }
            0x26 => { let ea = self.am_dp(bus); self.rmw(bus, ea, |c, v| c.rol_v(v)); }
            0x27 => { let ea = self.am_dp_ind_long(bus); let v = self.rd_m(bus, ea); self.and_v(v); }
            0x28 => { let mut v = self.pop8(bus); if self.e { v |= FLAG_M | FLAG_X; } self.set_p_from(v); } // PLP
            0x29 => { let v = self.fetch_m(bus); self.and_v(v); }
            0x2A => self.rol_a(),
            0x2B => { let lo = self.pop8(bus) as u16; let hi = self.pop8(bus) as u16; self.d = lo | (hi << 8); let d = self.d; self.set_nz16(d); } // PLD
            0x2C => { let ea = self.am_abs(bus); self.bit_m(bus, ea); }
            0x2D => { let ea = self.am_abs(bus); let v = self.rd_m(bus, ea); self.and_v(v); }
            0x2E => { let ea = self.am_abs(bus); self.rmw(bus, ea, |c, v| c.rol_v(v)); }
            0x2F => { let ea = self.am_abs_long(bus); let v = self.rd_m(bus, ea); self.and_v(v); }

            // ===== Row 3 =====
            0x30 => self.branch(bus, self.p & FLAG_N != 0), // BMI
            0x31 => { let (ea, c) = self.am_dp_ind_y(bus); self.pcross(bus, c); let v = self.rd_m(bus, ea); self.and_v(v); }
            0x32 => { let ea = self.am_dp_ind(bus); let v = self.rd_m(bus, ea); self.and_v(v); }
            0x33 => { let (ea, c) = self.am_sr_ind_y(bus); self.pcross(bus, c); let v = self.rd_m(bus, ea); self.and_v(v); }
            0x34 => { let ea = self.am_dp_x(bus); self.bit_m(bus, ea); }
            0x35 => { let ea = self.am_dp_x(bus); let v = self.rd_m(bus, ea); self.and_v(v); }
            0x36 => { let ea = self.am_dp_x(bus); self.rmw(bus, ea, |c, v| c.rol_v(v)); }
            0x37 => { let ea = self.am_dp_ind_long_y(bus); let v = self.rd_m(bus, ea); self.and_v(v); }
            0x38 => self.set_flag(FLAG_C, true), // SEC
            0x39 => { let (ea, c) = self.am_abs_y(bus); self.pcross(bus, c); let v = self.rd_m(bus, ea); self.and_v(v); }
            0x3A => self.dec_a(), // DEA
            0x3B => { // TSC: always transfers the full SP; size depends on E, not M.
                if self.e { self.set_al(self.sp as u8); self.set_nz8(self.sp as u8); }
                else { self.a = self.sp; self.set_nz16(self.sp); }
            }
            0x3C => { let (ea, c) = self.am_abs_x(bus); self.pcross(bus, c); self.bit_m(bus, ea); }
            0x3D => { let (ea, c) = self.am_abs_x(bus); self.pcross(bus, c); let v = self.rd_m(bus, ea); self.and_v(v); }
            0x3E => { let (ea, _) = self.am_abs_x(bus); self.rmw(bus, ea, |c, v| c.rol_v(v)); }
            0x3F => { let ea = self.am_abs_long_x(bus); let v = self.rd_m(bus, ea); self.and_v(v); }

            // ===== Row 4 =====
            0x40 => { // RTI
                let p = self.pop8(bus); self.set_p_from(p);
                let lo = self.pop8(bus) as u16; let hi = self.pop8(bus) as u16;
                self.pc = lo | (hi << 8);
                if !self.e { self.k = self.pop8(bus); }
            }
            0x41 => { let ea = self.am_dp_ind_x(bus); let v = self.rd_m(bus, ea); self.eor_v(v); }
            0x42 => { self.fetch8(bus); } // WDM (reserved 2-byte)
            0x43 => { let ea = self.am_sr(bus); let v = self.rd_m(bus, ea); self.eor_v(v); }
            0x44 => self.block_move(bus, true), // MVP
            0x45 => { let ea = self.am_dp(bus); let v = self.rd_m(bus, ea); self.eor_v(v); }
            0x46 => { let ea = self.am_dp(bus); self.rmw(bus, ea, |c, v| c.lsr_v(v)); }
            0x47 => { let ea = self.am_dp_ind_long(bus); let v = self.rd_m(bus, ea); self.eor_v(v); }
            0x48 => self.push_acc(bus), // PHA
            0x49 => { let v = self.fetch_m(bus); self.eor_v(v); }
            0x4A => self.lsr_a(),
            0x4B => self.push8(bus, self.k), // PHK
            0x4C => { let a = self.fetch16(bus); self.pc = a; } // JMP abs
            0x4D => { let ea = self.am_abs(bus); let v = self.rd_m(bus, ea); self.eor_v(v); }
            0x4E => { let ea = self.am_abs(bus); self.rmw(bus, ea, |c, v| c.lsr_v(v)); }
            0x4F => { let ea = self.am_abs_long(bus); let v = self.rd_m(bus, ea); self.eor_v(v); }

            // ===== Row 5 =====
            0x50 => self.branch(bus, self.p & FLAG_V == 0), // BVC
            0x51 => { let (ea, c) = self.am_dp_ind_y(bus); self.pcross(bus, c); let v = self.rd_m(bus, ea); self.eor_v(v); }
            0x52 => { let ea = self.am_dp_ind(bus); let v = self.rd_m(bus, ea); self.eor_v(v); }
            0x53 => { let (ea, c) = self.am_sr_ind_y(bus); self.pcross(bus, c); let v = self.rd_m(bus, ea); self.eor_v(v); }
            0x54 => self.block_move(bus, false), // MVN
            0x55 => { let ea = self.am_dp_x(bus); let v = self.rd_m(bus, ea); self.eor_v(v); }
            0x56 => { let ea = self.am_dp_x(bus); self.rmw(bus, ea, |c, v| c.lsr_v(v)); }
            0x57 => { let ea = self.am_dp_ind_long_y(bus); let v = self.rd_m(bus, ea); self.eor_v(v); }
            0x58 => self.set_flag(FLAG_I, false), // CLI
            0x59 => { let (ea, c) = self.am_abs_y(bus); self.pcross(bus, c); let v = self.rd_m(bus, ea); self.eor_v(v); }
            0x5A => self.push_idx(bus, self.y_val(), self.x8()), // PHY
            0x5B => { self.d = self.a; self.set_nz16(self.d); } // TCD: always 16-bit
            0x5C => { let a = self.fetch24(bus); self.pc = a as u16; self.k = (a >> 16) as u8; } // JML abs long
            0x5D => { let (ea, c) = self.am_abs_x(bus); self.pcross(bus, c); let v = self.rd_m(bus, ea); self.eor_v(v); }
            0x5E => { let (ea, _) = self.am_abs_x(bus); self.rmw(bus, ea, |c, v| c.lsr_v(v)); }
            0x5F => { let ea = self.am_abs_long_x(bus); let v = self.rd_m(bus, ea); self.eor_v(v); }

            // ===== Row 6 =====
            0x60 => { let a = self.pop16(bus); self.pc = a.wrapping_add(1); } // RTS
            0x61 => { let ea = self.am_dp_ind_x(bus); self.adc(bus, ea); }
            0x62 => { let off = self.fetch16(bus) as i16; let a = (self.pc as i32 + off as i32) as u16; self.push16(bus, a); } // PER
            0x63 => { let ea = self.am_sr(bus); self.adc(bus, ea); }
            0x64 => { let ea = self.am_dp(bus); self.wr_m(bus, ea, 0); } // STZ dp
            0x65 => { let ea = self.am_dp(bus); self.adc(bus, ea); }
            0x66 => { let ea = self.am_dp(bus); self.rmw(bus, ea, |c, v| c.ror_v(v)); }
            0x67 => { let ea = self.am_dp_ind_long(bus); self.adc(bus, ea); }
            0x68 => self.pull_acc(bus), // PLA
            0x69 => { let v = self.fetch_m(bus); self.adc_imm(v); }
            0x6A => self.ror_a(),
            0x6B => { let lo = self.pop8(bus) as u16; let hi = self.pop8(bus) as u16; self.k = self.pop8(bus); self.pc = (lo | (hi << 8)).wrapping_add(1); } // RTL
            0x6C => { // JMP (abs)
                let a = self.fetch16(bus);
                let ptr = (self.k as u32) << 16 | a as u32;
                let lo = bus.read(ptr) as u16;
                let hi = if self.e && (a & 0xFF) == 0xFF {
                    bus.read(((self.k as u32) << 16) | (a & 0xFF00) as u32) as u16
                } else {
                    bus.read(ptr.wrapping_add(1)) as u16
                };
                self.pc = lo | (hi << 8);
            }
            0x6D => { let ea = self.am_abs(bus); self.adc(bus, ea); }
            0x6E => { let ea = self.am_abs(bus); self.rmw(bus, ea, |c, v| c.ror_v(v)); }
            0x6F => { let ea = self.am_abs_long(bus); self.adc(bus, ea); }

            // ===== Row 7 =====
            0x70 => self.branch(bus, self.p & FLAG_V != 0), // BVS
            0x71 => { let (ea, c) = self.am_dp_ind_y(bus); self.pcross(bus, c); self.adc(bus, ea); }
            0x72 => { let ea = self.am_dp_ind(bus); self.adc(bus, ea); }
            0x73 => { let (ea, c) = self.am_sr_ind_y(bus); self.pcross(bus, c); self.adc(bus, ea); }
            0x74 => { let ea = self.am_dp_x(bus); self.wr_m(bus, ea, 0); } // STZ dp,X
            0x75 => { let ea = self.am_dp_x(bus); self.adc(bus, ea); }
            0x76 => { let ea = self.am_dp_x(bus); self.rmw(bus, ea, |c, v| c.ror_v(v)); }
            0x77 => { let ea = self.am_dp_ind_long_y(bus); self.adc(bus, ea); }
            0x78 => self.set_flag(FLAG_I, true), // SEI
            0x79 => { let (ea, c) = self.am_abs_y(bus); self.pcross(bus, c); self.adc(bus, ea); }
            0x7A => self.pull_idx(bus, false), // PLY
            0x7B => { self.a = self.d; self.set_nz16(self.d); } // TDC: always 16-bit
            0x7C => { // JMP (abs,X)
                let a = self.fetch16(bus);
                let ptr = ((self.k as u32) << 16 | a as u32).wrapping_add(self.x_val() as u32);
                self.pc = self.rd16(bus, ptr);
            }
            0x7D => { let (ea, c) = self.am_abs_x(bus); self.pcross(bus, c); self.adc(bus, ea); }
            0x7E => { let (ea, _) = self.am_abs_x(bus); self.rmw(bus, ea, |c, v| c.ror_v(v)); }
            0x7F => { let ea = self.am_abs_long_x(bus); self.adc(bus, ea); }

            // ===== Row 8 =====
            0x80 => self.branch(bus, true), // BRA
            0x81 => { let ea = self.am_dp_ind_x(bus); self.wr_m(bus, ea, self.a_val()); } // STA (dp,X)
            0x82 => self.branch16(bus, true), // BRL
            0x83 => { let ea = self.am_sr(bus); self.wr_m(bus, ea, self.a_val()); } // STA sr,S
            0x84 => { let ea = self.am_dp(bus); self.wr_idx(bus, ea, self.y_val()); } // STY dp
            0x85 => { let ea = self.am_dp(bus); self.wr_m(bus, ea, self.a_val()); } // STA dp
            0x86 => { let ea = self.am_dp(bus); self.wr_idx(bus, ea, self.x_val()); } // STX dp
            0x87 => { let ea = self.am_dp_ind_long(bus); self.wr_m(bus, ea, self.a_val()); } // STA [dp]
            0x88 => { self.set_y(self.y_val().wrapping_sub(1)); let yv = self.y_val(); self.set_nz_idx(yv); } // DEY
            0x89 => { let v = self.fetch_m(bus); self.bit_imm(v); } // BIT #imm
            0x8A => { let v = self.x_val(); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); } // TXA
            0x8B => self.push8(bus, self.db), // PHB
            0x8C => { let ea = self.am_abs(bus); self.wr_idx(bus, ea, self.y_val()); } // STY abs
            0x8D => { let ea = self.am_abs(bus); self.wr_m(bus, ea, self.a_val()); } // STA abs
            0x8E => { let ea = self.am_abs(bus); self.wr_idx(bus, ea, self.x_val()); } // STX abs
            0x8F => { let ea = self.am_abs_long(bus); self.wr_m(bus, ea, self.a_val()); } // STA abs long

            // ===== Row 9 =====
            0x90 => self.branch(bus, !self.carry()), // BCC
            0x91 => { let (ea, _) = self.am_dp_ind_y(bus); self.wr_m(bus, ea, self.a_val()); } // STA (dp),Y
            0x92 => { let ea = self.am_dp_ind(bus); self.wr_m(bus, ea, self.a_val()); } // STA (dp)
            0x93 => { let (ea, _) = self.am_sr_ind_y(bus); self.wr_m(bus, ea, self.a_val()); } // STA (sr,S),Y
            0x94 => { let ea = self.am_dp_x(bus); self.wr_idx(bus, ea, self.y_val()); } // STY dp,X
            0x95 => { let ea = self.am_dp_x(bus); self.wr_m(bus, ea, self.a_val()); } // STA dp,X
            0x96 => { let ea = self.am_dp_y(bus); self.wr_idx(bus, ea, self.x_val()); } // STX dp,Y
            0x97 => { let ea = self.am_dp_ind_long_y(bus); self.wr_m(bus, ea, self.a_val()); } // STA [dp],Y
            0x98 => { let v = self.y_val(); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); } // TYA
            0x99 => { let (ea, _) = self.am_abs_y(bus); self.wr_m(bus, ea, self.a_val()); } // STA abs,Y
            0x9A => self.sp = self.x_val(), // TXS
            0x9B => { let v = self.x_val(); self.set_y(v); let yv = self.y_val(); self.set_nz_idx(yv); } // TXY
            0x9C => { let ea = self.am_abs(bus); self.wr_m(bus, ea, 0); } // STZ abs
            0x9D => { let (ea, _) = self.am_abs_x(bus); self.wr_m(bus, ea, self.a_val()); } // STA abs,X
            0x9E => { let (ea, _) = self.am_abs_x(bus); self.wr_m(bus, ea, 0); } // STZ abs,X
            0x9F => { let ea = self.am_abs_long_x(bus); self.wr_m(bus, ea, self.a_val()); } // STA abs long,X

            // ===== Row A =====
            0xA0 => { let v = self.fetch_idx(bus); self.set_y(v); let yv = self.y_val(); self.set_nz_idx(yv); } // LDY #imm
            0xA1 => { let ea = self.am_dp_ind_x(bus); let v = self.rd_m(bus, ea); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); } // LDA (dp,X)
            0xA2 => { let v = self.fetch_idx(bus); self.set_x(v); let xv = self.x_val(); self.set_nz_idx(xv); } // LDX #imm
            0xA3 => { let ea = self.am_sr(bus); let v = self.rd_m(bus, ea); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); }
            0xA4 => { let ea = self.am_dp(bus); let v = self.rd_idx(bus, ea); self.set_y(v); let yv = self.y_val(); self.set_nz_idx(yv); } // LDY dp
            0xA5 => { let ea = self.am_dp(bus); let v = self.rd_m(bus, ea); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); } // LDA dp
            0xA6 => { let ea = self.am_dp(bus); let v = self.rd_idx(bus, ea); self.set_x(v); let xv = self.x_val(); self.set_nz_idx(xv); } // LDX dp
            0xA7 => { let ea = self.am_dp_ind_long(bus); let v = self.rd_m(bus, ea); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); }
            0xA8 => { self.set_y(self.a); let yv = self.y_val(); self.set_nz_idx(yv); } // TAY: read full A, size by X
            0xA9 => { let v = self.fetch_m(bus); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); } // LDA #imm
            0xAA => { self.set_x(self.a); let xv = self.x_val(); self.set_nz_idx(xv); } // TAX: read full A, size by X
            0xAB => { self.db = self.pop8(bus); let db = self.db; self.set_nz8(db); } // PLB
            0xAC => { let ea = self.am_abs(bus); let v = self.rd_idx(bus, ea); self.set_y(v); let yv = self.y_val(); self.set_nz_idx(yv); } // LDY abs
            0xAD => { let ea = self.am_abs(bus); let v = self.rd_m(bus, ea); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); } // LDA abs
            0xAE => { let ea = self.am_abs(bus); let v = self.rd_idx(bus, ea); self.set_x(v); let xv = self.x_val(); self.set_nz_idx(xv); } // LDX abs
            0xAF => { let ea = self.am_abs_long(bus); let v = self.rd_m(bus, ea); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); } // LDA abs long

            // ===== Row B =====
            0xB0 => self.branch(bus, self.carry()), // BCS
            0xB1 => { let (ea, c) = self.am_dp_ind_y(bus); self.pcross(bus, c); let v = self.rd_m(bus, ea); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); } // LDA (dp),Y
            0xB2 => { let ea = self.am_dp_ind(bus); let v = self.rd_m(bus, ea); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); } // LDA (dp)
            0xB3 => { let (ea, c) = self.am_sr_ind_y(bus); self.pcross(bus, c); let v = self.rd_m(bus, ea); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); }
            0xB4 => { let ea = self.am_dp_x(bus); let v = self.rd_idx(bus, ea); self.set_y(v); let yv = self.y_val(); self.set_nz_idx(yv); } // LDY dp,X
            0xB5 => { let ea = self.am_dp_x(bus); let v = self.rd_m(bus, ea); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); } // LDA dp,X
            0xB6 => { let ea = self.am_dp_y(bus); let v = self.rd_idx(bus, ea); self.set_x(v); let xv = self.x_val(); self.set_nz_idx(xv); } // LDX dp,Y
            0xB7 => { let ea = self.am_dp_ind_long_y(bus); let v = self.rd_m(bus, ea); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); }
            0xB8 => self.set_flag(FLAG_V, false), // CLV
            0xB9 => { let (ea, c) = self.am_abs_y(bus); self.pcross(bus, c); let v = self.rd_m(bus, ea); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); } // LDA abs,Y
            0xBA => { let sp = self.sp; self.set_x(sp); let xv = self.x_val(); self.set_nz_idx(xv); } // TSX
            0xBB => { let v = self.y_val(); self.set_x(v); let xv = self.x_val(); self.set_nz_idx(xv); } // TYX
            0xBC => { let (ea, c) = self.am_abs_x(bus); self.pcross(bus, c); let v = self.rd_idx(bus, ea); self.set_y(v); let yv = self.y_val(); self.set_nz_idx(yv); } // LDY abs,X
            0xBD => { let (ea, c) = self.am_abs_x(bus); self.pcross(bus, c); let v = self.rd_m(bus, ea); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); } // LDA abs,X
            0xBE => { let (ea, c) = self.am_abs_y(bus); self.pcross(bus, c); let v = self.rd_idx(bus, ea); self.set_x(v); let xv = self.x_val(); self.set_nz_idx(xv); } // LDX abs,Y
            0xBF => { let ea = self.am_abs_long_x(bus); let v = self.rd_m(bus, ea); self.a = self.store_a(v); let av = self.a_val(); self.set_nz_m(av); } // LDA abs long,X

            // ===== Row C =====
            0xC0 => { let v = self.fetch_idx(bus); let yv = self.y_val(); self.cmp_idx(yv, v); } // CPY #imm
            0xC1 => { let ea = self.am_dp_ind_x(bus); self.cmp_m(bus, ea); } // CMP (dp,X)
            0xC2 => { let m = self.fetch8(bus); self.rep(m); } // REP
            0xC3 => { let ea = self.am_sr(bus); self.cmp_m(bus, ea); }
            0xC4 => { let ea = self.am_dp(bus); let v = self.rd_idx(bus, ea); let yv = self.y_val(); self.cmp_idx(yv, v); } // CPY dp
            0xC5 => { let ea = self.am_dp(bus); self.cmp_m(bus, ea); } // CMP dp
            0xC6 => { let ea = self.am_dp(bus); self.rmw(bus, ea, |c, v| c.dec_v(v)); } // DEC dp
            0xC7 => { let ea = self.am_dp_ind_long(bus); self.cmp_m(bus, ea); }
            0xC8 => { self.set_y(self.y_val().wrapping_add(1)); let yv = self.y_val(); self.set_nz_idx(yv); } // INY
            0xC9 => { let v = self.fetch_m(bus); if self.m8() { let al = self.al(); self.cmp8(al, v as u8); } else { let aa = self.a; self.cmp16(aa, v); } } // CMP #imm
            0xCA => { self.set_x(self.x_val().wrapping_sub(1)); let xv = self.x_val(); self.set_nz_idx(xv); } // DEX
            0xCB => { self.waiting = true; } // WAI
            0xCC => { let ea = self.am_abs(bus); let v = self.rd_idx(bus, ea); let yv = self.y_val(); self.cmp_idx(yv, v); } // CPY abs
            0xCD => { let ea = self.am_abs(bus); self.cmp_m(bus, ea); } // CMP abs
            0xCE => { let ea = self.am_abs(bus); self.rmw(bus, ea, |c, v| c.dec_v(v)); } // DEC abs
            0xCF => { let ea = self.am_abs_long(bus); self.cmp_m(bus, ea); }

            // ===== Row D =====
            0xD0 => self.branch(bus, self.p & FLAG_Z == 0), // BNE
            0xD1 => { let (ea, c) = self.am_dp_ind_y(bus); self.pcross(bus, c); self.cmp_m(bus, ea); }
            0xD2 => { let ea = self.am_dp_ind(bus); self.cmp_m(bus, ea); }
            0xD3 => { let (ea, c) = self.am_sr_ind_y(bus); self.pcross(bus, c); self.cmp_m(bus, ea); }
            0xD4 => { let ea = self.am_dp(bus); let v = self.rd16(bus, ea); self.push16(bus, v); } // PEI (dp)
            0xD5 => { let ea = self.am_dp_x(bus); self.cmp_m(bus, ea); }
            0xD6 => { let ea = self.am_dp_x(bus); self.rmw(bus, ea, |c, v| c.dec_v(v)); }
            0xD7 => { let ea = self.am_dp_ind_long_y(bus); self.cmp_m(bus, ea); }
            0xD8 => self.set_flag(FLAG_D, false), // CLD
            0xD9 => { let (ea, c) = self.am_abs_y(bus); self.pcross(bus, c); self.cmp_m(bus, ea); }
            0xDA => self.push_idx(bus, self.x_val(), self.x8()), // PHX
            0xDB => { self.stopped = true; } // STP
            0xDC => { // JMP [abs] (indirect long)
                let a = self.fetch16(bus);
                let ptr = (self.k as u32) << 16 | a as u32;
                self.pc = self.rd16(bus, ptr);
                self.k = self.rd8(bus, ptr.wrapping_add(2));
            }
            0xDD => { let (ea, c) = self.am_abs_x(bus); self.pcross(bus, c); self.cmp_m(bus, ea); }
            0xDE => { let (ea, _) = self.am_abs_x(bus); self.rmw(bus, ea, |c, v| c.dec_v(v)); }
            0xDF => { let ea = self.am_abs_long_x(bus); self.cmp_m(bus, ea); }

            // ===== Row E =====
            0xE0 => { let v = self.fetch_idx(bus); let xv = self.x_val(); self.cmp_idx(xv, v); } // CPX #imm
            0xE1 => { let ea = self.am_dp_ind_x(bus); self.sbc(bus, ea); } // SBC (dp,X)
            0xE2 => { let m = self.fetch8(bus); self.sep(m); } // SEP
            0xE3 => { let ea = self.am_sr(bus); self.sbc(bus, ea); }
            0xE4 => { let ea = self.am_dp(bus); let v = self.rd_idx(bus, ea); let xv = self.x_val(); self.cmp_idx(xv, v); } // CPX dp
            0xE5 => { let ea = self.am_dp(bus); self.sbc(bus, ea); } // SBC dp
            0xE6 => { let ea = self.am_dp(bus); self.rmw(bus, ea, |c, v| c.inc_v(v)); } // INC dp
            0xE7 => { let ea = self.am_dp_ind_long(bus); self.sbc(bus, ea); }
            0xE8 => { self.set_x(self.x_val().wrapping_add(1)); let xv = self.x_val(); self.set_nz_idx(xv); } // INX
            0xE9 => { let v = self.fetch_m(bus); self.sbc_imm(v); } // SBC #imm
            0xEA => {} // NOP
            0xEB => { let lo = self.a as u8; let hi = (self.a >> 8) as u8; self.a = (lo as u16) << 8 | hi as u16; let al = self.al(); self.set_nz8(al); } // XBA
            0xEC => { let ea = self.am_abs(bus); let v = self.rd_idx(bus, ea); let xv = self.x_val(); self.cmp_idx(xv, v); } // CPX abs
            0xED => { let ea = self.am_abs(bus); self.sbc(bus, ea); } // SBC abs
            0xEE => { let ea = self.am_abs(bus); self.rmw(bus, ea, |c, v| c.inc_v(v)); } // INC abs
            0xEF => { let ea = self.am_abs_long(bus); self.sbc(bus, ea); }

            // ===== Row F =====
            0xF0 => self.branch(bus, self.p & FLAG_Z != 0), // BEQ
            0xF1 => { let (ea, c) = self.am_dp_ind_y(bus); self.pcross(bus, c); self.sbc(bus, ea); }
            0xF2 => { let ea = self.am_dp_ind(bus); self.sbc(bus, ea); }
            0xF3 => { let (ea, c) = self.am_sr_ind_y(bus); self.pcross(bus, c); self.sbc(bus, ea); }
            0xF4 => { let a = self.fetch16(bus); self.push16(bus, a); } // PEA
            0xF5 => { let ea = self.am_dp_x(bus); self.sbc(bus, ea); }
            0xF6 => { let ea = self.am_dp_x(bus); self.rmw(bus, ea, |c, v| c.inc_v(v)); }
            0xF7 => { let ea = self.am_dp_ind_long_y(bus); self.sbc(bus, ea); }
            0xF8 => self.set_flag(FLAG_D, true), // SED
            0xF9 => { let (ea, c) = self.am_abs_y(bus); self.pcross(bus, c); self.sbc(bus, ea); }
            0xFA => self.pull_idx(bus, true), // PLX
            0xFB => { // XCE
                let e = self.e;
                self.e = self.carry();
                self.set_flag(FLAG_C, e);
                if self.e { self.p |= FLAG_M | FLAG_X; self.sp = (self.sp & 0xFF) | 0x0100; }
            }
            0xFC => { // JSR (abs,X)
                let a = self.fetch16(bus);
                let ptr = ((self.k as u32) << 16 | a as u32).wrapping_add(self.x_val() as u32);
                let ret = self.pc.wrapping_sub(1);
                self.push8(bus, (ret >> 8) as u8);
                self.push8(bus, ret as u8);
                self.pc = self.rd16(bus, ptr);
            }
            0xFD => { let (ea, c) = self.am_abs_x(bus); self.pcross(bus, c); self.sbc(bus, ea); }
            0xFE => { let (ea, _) = self.am_abs_x(bus); self.rmw(bus, ea, |c, v| c.inc_v(v)); } // INC abs,X
            0xFF => { let ea = self.am_abs_long_x(bus); self.sbc(bus, ea); }

            _ => { bus.unhandled_op = bus.unhandled_op.saturating_add(1); }
        }
    }

    fn push_acc(&mut self, bus: &mut Bus) {
        if self.m8() { self.push8(bus, self.al()); }
        else { self.push8(bus, (self.a >> 8) as u8); self.push8(bus, self.a as u8); }
    }
    fn pull_acc(&mut self, bus: &mut Bus) {
        if self.m8() { let v = self.pop8(bus); self.set_al(v); self.set_nz8(v); }
        else { let lo = self.pop8(bus) as u16; let hi = self.pop8(bus) as u16; self.a = lo | (hi << 8); let a = self.a; self.set_nz16(a); }
    }
    fn push_idx(&mut self, bus: &mut Bus, v: u16, eight: bool) {
        if eight { self.push8(bus, v as u8); } else { self.push16(bus, v); }
    }
    fn pull_idx(&mut self, bus: &mut Bus, is_x: bool) {
        if self.x8() {
            let v = self.pop8(bus) as u16;
            if is_x { self.set_x(v); let xb = self.x as u8; self.set_nz8(xb); }
            else { self.set_y(v); let yb = self.y as u8; self.set_nz8(yb); }
        } else {
            let v = self.pop16(bus);
            if is_x { self.set_x(v); let xv = self.x; self.set_nz16(xv); }
            else { self.set_y(v); let yv = self.y; self.set_nz16(yv); }
        }
    }

    pub fn next_exec_pc(&self) -> u32 {
        (self.k as u32) << 16 | self.pc as u32
    }

    pub fn snap(&mut self, s: &mut Snap) {
        s.tag("CPU ");
        s.u16(&mut self.a);
        s.u16(&mut self.x);
        s.u16(&mut self.y);
        s.u16(&mut self.sp);
        s.u16(&mut self.pc);
        s.u8(&mut self.k);
        s.u8(&mut self.db);
        s.u16(&mut self.d);
        s.u8(&mut self.p);
        s.bool(&mut self.e);
        s.u64(&mut self.instructions);
        s.bool(&mut self.stopped);
        s.bool(&mut self.waiting);
        s.bool(&mut self.nmi_pending);
        s.bool(&mut self.irq_pending);
        s.tag("ENDC");
    }
}
