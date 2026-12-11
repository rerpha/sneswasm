//! CPU instruction-level regression tests: build a tiny LoROM with hand-assembled
//! 65C816 code at the reset entry, run it, and inspect WRAM (bank 00) afterwards.

use sneswasm_core::Snes;

/// Build a 32 KB LoROM whose reset vector points at offset 0 (00:8000) and whose
/// internal header is checksummed. `code` is placed at ROM offset 0.
fn rom_with(code: &[u8]) -> Vec<u8> {
    let mut rom = vec![0u8; 0x8000];
    rom[..code.len()].copy_from_slice(code);
    // reset vector -> 0x8000
    rom[0x7FFC] = 0x00;
    rom[0x7FFD] = 0x80;
    // internal header at 0x7FC0
    rom[0x7FD5] = 0x20; // LoROM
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

fn run(rom: Vec<u8>, frames: u32) -> Snes {
    let mut snes = Snes::new();
    snes.load_rom(&rom).expect("load");
    for _ in 0..frames {
        snes.run_frame();
    }
    snes
}

#[test]
fn sep_rep_actually_toggle_m_and_x() {
    // CLC; XCE (-> native); REP #$30 (16-bit A & index); LDA #$1234; STA $0000;
    // SEP #$20 (8-bit A); LDA #$56; STA $0002; loop.
    let code: Vec<u8> = vec![
        0x18,                         // CLC
        0xFB,                         // XCE  -> native mode
        0xC2, 0x30,                   // REP #$30  (clear M and X -> 16-bit)
        0xA9, 0x34, 0x12,             // LDA #$1234 (16-bit immediate)
        0x8D, 0x00, 0x00,             // STA $0000  (writes 2 bytes)
        0xE2, 0x20,                   // SEP #$20  (set M -> 8-bit A)
        0xA9, 0x56,                   // LDA #$56   (8-bit immediate)
        0x8D, 0x02, 0x00,             // STA $0002
        0x80, 0xFE,                   // BRA $-2 (loop forever)
    ];
    let snes = run(rom_with(&code), 5);
    let w = &snes.bus.wram;
    assert_eq!(w[0], 0x34, "WRAM[0] = low byte of 16-bit store");
    assert_eq!(w[1], 0x12, "WRAM[1] = high byte of 16-bit store (REP #$30 must clear M)");
    assert_eq!(w[2], 0x56, "WRAM[2] = 8-bit store after SEP #$20");
}

#[test]
fn brl_uses_correct_relative_target() {
    // CLC; XCE (native); REP #$30; BRL +5 (skip 5 bytes); LDA #$1111 (skipped);
    // STA $0000; the landing code: LDA #$ABCD; STA $0002; loop.
    // BRL is 3 bytes: 0x82, lo, hi. Target = next-instruction PC + offset.
    let mut code: Vec<u8> = vec![
        0x18,                         // CLC
        0xFB,                         // XCE
        0xC2, 0x30,                   // REP #$30
        0x82, 0x05, 0x00,             // BRL +5  (skip the next 5 bytes: A9 11 11 8D 00 00 = 6 bytes? fix below)
    ];
    // The skipped block: LDA #$1111 (3 bytes) + STA $0000 (3 bytes) = 6 bytes.
    // After BRL (opcode at idx4, offset at idx5,6), next instr is at code[7]. We
    // land after the 6-byte block at code[13], so offset = 6. Set indices 5 & 6.
    code[5] = 0x06; // lo of +6
    code[6] = 0x00; // hi
    // skipped block (must NOT execute):
    code.extend_from_slice(&[0xA9, 0x11, 0x11]); // LDA #$1111
    code.extend_from_slice(&[0x8D, 0x00, 0x00]); // STA $0000
    // landing block:
    code.extend_from_slice(&[0xA9, 0xCD, 0xAB]); // LDA #$ABCD
    code.extend_from_slice(&[0x8D, 0x02, 0x00]); // STA $0002
    code.extend_from_slice(&[0x80, 0xFE]);       // BRA $-2 loop

    let snes = run(rom_with(&code), 5);
    let w = &snes.bus.wram;
    assert_eq!(&w[0..2], &[0x00, 0x00], "skipped store did not execute");
    assert_eq!(&w[2..4], &[0xCD, 0xAB], "BRL landed on the correct target");
}

#[test]
fn mvn_copies_a_block_and_sets_db() {
    // CLC; XCE; REP #$30; fill source region $0200.. with pattern; set A=count-1,
    // X=src index, Y=dst index; MVN #0,#0; then read back dst via the CPU? We
    // verify by inspecting WRAM directly after running.
    let mut code: Vec<u8> = vec![
        0x18,                         // CLC
        0xFB,                         // XCE
        0xC2, 0x30,                   // REP #$30
        // Fill source bytes $0200,$0201,$0202 with 0x4F using 8-bit stores:
        0xE2, 0x20,                   // SEP #$20 (8-bit A)
        0xA9, 0x4F,                   // LDA #$4F
        0x8D, 0x00, 0x02,             // STA $0200
        0x8D, 0x01, 0x02,             // STA $0201
        0x8D, 0x02, 0x02,             // STA $0202
        0xC2, 0x30,                   // REP #$30 (16-bit again)
        0xA9, 0x02, 0x00,             // LDA #$0002  (count-1 = 2 -> 3 bytes)
        0xA2, 0x00, 0x02,             // LDX #$0200  (source index)
        0xA0, 0x00, 0x03,             // LDY #$0300  (dest index)
        0x54, 0x00, 0x00,             // MVN #0,#0  (dst bank 0, src bank 0)
        0x80, 0xFE,                   // BRA $-2
    ];
    let _ = &mut code;
    let snes = run(rom_with(&code), 10);
    let w = &snes.bus.wram;
    assert_eq!(&w[0x300..0x303], &[0x4F, 0x4F, 0x4F], "MVN copied 3 bytes 0200->0300");
    assert_eq!(snes.cpu.db, 0, "MVN leaves DB = destination bank");
}
