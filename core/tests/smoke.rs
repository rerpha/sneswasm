//! Smoke test: build a minimal LoROM cartridge, boot it, run frames, and
//! round-trip a save state. Verifies the CPU, bus and PPU stay consistent.

use sneswasm_core::Snes;

/// Construct a 32 KB LoROM image with a valid internal header whose reset
/// vector points at an infinite `BRA $-2` loop, plus an SRAM byte the game
/// writes via the cartridge save API.
fn make_rom() -> Vec<u8> {
    let mut rom = vec![0u8; 0x8000];
    // Reset vector -> 0x8000 (bank 0). LoROM maps 00:8000 to ROM offset 0.
    rom[0x7FFC] = 0x00;
    rom[0x7FFD] = 0x80;
    // Program: BRA $-2 (0x80 0xFE) at offset 0.
    rom[0] = 0x80;
    rom[1] = 0xFE;
    // Internal header at 0x7FC0.
    let title = b"SNESWASM TEST        ";
    rom[0x7FC0..0x7FC0 + 21].copy_from_slice(title);
    rom[0x7FD5] = 0x20; // map type: LoROM
    rom[0x7FD7] = 0x0A; // ROM size code (2^(10+0x0A) bytes)
    // Compute checksum (sum of all bytes except 0x7FDE/DF and 0x7FE0/E1).
    let mut sum: u32 = 0;
    for (i, &b) in rom.iter().enumerate() {
        if i == 0x7FDE || i == 0x7FDF || i == 0x7FE0 || i == 0x7FE1 {
            continue;
        }
        sum = sum.wrapping_add(b as u32);
    }
    let cksum = (sum & 0xFFFF) as u16;
    let inv = cksum ^ 0xFFFF;
    rom[0x7FDE] = cksum as u8;
    rom[0x7FDF] = (cksum >> 8) as u8;
    rom[0x7FE0] = inv as u8;
    rom[0x7FE1] = (inv >> 8) as u8;
    rom
}

#[test]
fn boots_and_runs_frames() {
    let rom = make_rom();
    let mut snes = Snes::new();
    snes.load_rom(&rom).expect("load");
    assert_eq!(snes.title(), "SNESWASM TEST");
    let start = snes.bus.frame_count;
    for _ in 0..10 {
        snes.run_frame();
    }
    assert!(snes.bus.frame_count > start, "frame counter advanced");
    assert!(snes.cpu.instructions > 0, "CPU executed instructions");
}

#[test]
fn save_state_roundtrip() {
    let rom = make_rom();
    let mut snes = Snes::new();
    snes.load_rom(&rom).unwrap();
    snes.run_frame();
    snes.run_frame();
    let snap = snes.save_state();
    let pc_before = snes.cpu.next_exec_pc();
    snes.run_frame();
    snes.load_state(&snap).expect("load state");
    assert_eq!(snes.cpu.next_exec_pc(), pc_before, "PC restored");
    // reloading the same snapshot twice is idempotent
    let snap2 = snes.save_state();
    assert_eq!(snap2, snap, "save state is deterministic after reload");
}

#[test]
fn render_produces_buffer() {
    let rom = make_rom();
    let mut snes = Snes::new();
    snes.load_rom(&rom).unwrap();
    snes.run_frame();
    let mut buf = vec![];
    let (w, h) = snes.render(&mut buf);
    assert_eq!((w, h), (256, 224));
    assert_eq!(buf.len(), (w * h * 4) as usize);
}
