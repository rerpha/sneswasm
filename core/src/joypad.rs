//! Two 12-button SNES controllers with auto-joypad read (0x4218-0x421F) and the
//! legacy serial port (0x4016/0x4017).

use crate::state::Snap;

pub mod buttons {
    pub const B: u16 = 1 << 0;
    pub const Y: u16 = 1 << 1;
    pub const SELECT: u16 = 1 << 2;
    pub const START: u16 = 1 << 3;
    pub const UP: u16 = 1 << 4;
    pub const DOWN: u16 = 1 << 5;
    pub const LEFT: u16 = 1 << 6;
    pub const RIGHT: u16 = 1 << 7;
    pub const A: u16 = 1 << 8;
    pub const X: u16 = 1 << 9;
    pub const L: u16 = 1 << 10;
    pub const R: u16 = 1 << 11;
    pub const ALL: u16 = 0xFFF;
}

#[derive(Debug, Clone)]
pub struct Joypad {
    pub port1: u16, // bits set = pressed
    pub port2: u16,
    pub auto_read: bool,
    pub latched1: u16,
    pub latched2: u16,
    pub serial_pos: u8,
    pub serial1: u16,
    pub serial2: u16,
}

impl Default for Joypad {
    fn default() -> Self {
        Self::new()
    }
}

impl Joypad {
    pub fn new() -> Self {
        Joypad {
            port1: 0xFFF, port2: 0xFFF, auto_read: false,
            latched1: 0xFFF, latched2: 0xFFF,
            serial_pos: 0, serial1: 0xFFF, serial2: 0xFFF,
        }
    }

    pub fn set_buttons(&mut self, p1: u16, p2: u16) {
        self.port1 = p1 & buttons::ALL;
        self.port2 = p2 & buttons::ALL;
    }

    pub fn latch_and_read(&mut self) {
        self.latched1 = self.port1;
        self.latched2 = self.port2;
    }

    pub fn read_auto(&self, reg: u16) -> u8 {
        // bits are inverted (0 = pressed)
        match reg {
            0x4218 => (self.latched1 & 0xFF) as u8 ^ 0xFF,
            0x4219 => ((self.latched1 >> 8) & 0xFF) as u8 ^ 0xFF,
            0x421A => (self.latched2 & 0xFF) as u8 ^ 0xFF,
            0x421B => ((self.latched2 >> 8) & 0xFF) as u8 ^ 0xFF,
            0x421C => 0,
            0x421D => 0,
            0x421E => 0,
            0x421F => 0,
            _ => 0,
        }
    }

    pub fn write_old(&mut self, _reg: u16, v: u8) {
        if v & 1 != 0 {
            // latch
            self.serial1 = self.port1;
            self.serial2 = self.port2;
            self.serial_pos = 0;
        } else {
            self.serial_pos = 16;
        }
    }

    pub fn read_old(&mut self, reg: u16) -> u8 {
        // return serial bit; bit 0 = button (0=pressed), bits 1-5 = 0, bit 4..etc
        let (data, _) = if reg == 0x4016 { (self.serial1, 0) } else { (self.serial2, 1) };
        let bit = if self.serial_pos < 12 {
            ((data >> self.serial_pos) & 1) ^ 1
        } else { 1 };
        if self.serial_pos < 16 { self.serial_pos += 1; }
        bit as u8
    }

    pub fn snap(&mut self, s: &mut Snap) {
        s.tag("JOY ");
        s.u16(&mut self.port1);
        s.u16(&mut self.port2);
        s.bool(&mut self.auto_read);
        s.u16(&mut self.latched1);
        s.u16(&mut self.latched2);
        s.u8(&mut self.serial_pos);
        s.u16(&mut self.serial1);
        s.u16(&mut self.serial2);
        s.tag("ENDJ");
    }
}
