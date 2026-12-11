//! 65C816 transfer-instruction size tests: TCS/TSC/TCD/TDC are always 16-bit
//! in native mode (governed by E, not M); TAX/TAY read the full accumulator and
//! are sized by X.

use sneswasm_core::Snes;

fn rom_with(code: &[u8]) -> Vec<u8> {
    let mut rom = vec![0u8; 0x8000];
    rom[..code.len()].copy_from_slice(code);
    rom[0x7FFC] = 0x00; rom[0x7FFD] = 0x80; rom[0x7FD5] = 0x20;
    let mut sum: u32 = 0;
    for (i, &b) in rom.iter().enumerate() {
        if i == 0x7FDE || i == 0x7FDF || i == 0x7FE0 || i == 0x7FE1 { continue; }
        sum = sum.wrapping_add(b as u32);
    }
    let ck = (sum & 0xFFFF) as u16; let inv = ck ^ 0xFFFF;
    rom[0x7FDE] = ck as u8; rom[0x7FDF] = (ck >> 8) as u8;
    rom[0x7FE0] = inv as u8; rom[0x7FE1] = (inv >> 8) as u8;
    rom
}

fn run(code: &[u8], frames: u32) -> Snes {
    let mut s = Snes::new();
    s.load_rom(&rom_with(code)).unwrap();
    for _ in 0..frames { s.run_frame(); }
    s
}

#[test]
fn tcs_tsc_native_16_bit_regardless_of_m() {
    // CLC; XCE (native); SEP #$20 (8-bit A); LDA #$34 (8-bit, A=$34, B=$00);
    // PHA; LDA #$12 (8-bit); XBA (A=$12,B... swap -> A=$00? ); actually set up
    // a known 16-bit A then TCS, then TSC back with M=8, verifying 16-bit SP.
    // Simpler: REP #$30 (16-bit); LDA #$1234; TCS (SP=$1234); SEP #$20 (8-bit A);
    // LDA #$00 (A=$00 but B should be $12); XBA -> A=$12,B=$00... ;
    // To check SP stayed 16-bit: TSC into A (16-bit) then STA $0000..1.
    let code: Vec<u8> = vec![
        0x18, 0xFB,                         // CLC; XCE -> native
        0xC2, 0x30,                         // REP #$30 (16-bit A,X)
        0xA9, 0x34, 0x12,                   // LDA #$1234
        0x1B,                               // TCS -> SP = $1234 (16-bit)
        0xE2, 0x20,                         // SEP #$20 (8-bit A) -- must NOT truncate SP
        0x3B,                               // TSC -> A (16-bit) = SP = $1234
        0xC2, 0x30,                         // REP #$30 (16-bit to store full A)
        0x8D, 0x00, 0x00,                   // STA $0000 (16-bit)
        0x80, 0xFE,                         // loop
    ];
    let s = run(&code, 3);
    let w = &s.bus.wram;
    assert_eq!(s.cpu.sp, 0x1234, "TCS set full 16-bit SP in native mode");
    assert_eq!(&w[0..2], &[0x34, 0x12], "TSC returned full 16-bit SP with M=8 in between");
}

#[test]
fn tcd_tdc_always_16_bit() {
    // REP #$30; LDA #$ABCD; TCD (D=$ABCD); SEP #$20 (8-bit A); LDA #$00; TDC -> A=$ABCD.
    let code: Vec<u8> = vec![
        0x18, 0xFB, 0xC2, 0x30,             // CLC; XCE; REP #$30
        0xA9, 0xCD, 0xAB,                   // LDA #$ABCD
        0x5B,                               // TCD -> D = $ABCD
        0xE2, 0x20,                         // SEP #$20 (8-bit A)
        0xA9, 0x00,                         // LDA #$00 (A=$00, B=$AB)
        0x7B,                               // TDC -> A = D = $ABCD (full 16-bit, not just low byte)
        0xC2, 0x30,                         // REP #$30
        0x8D, 0x02, 0x00,                   // STA $0002
        0x80, 0xFE,
    ];
    let s = run(&code, 3);
    let w = &s.bus.wram;
    assert_eq!(s.cpu.d, 0xABCD, "TCD set full 16-bit D");
    assert_eq!(&w[2..4], &[0xCD, 0xAB], "TDC returned full 16-bit D with M=8 in between");
}

#[test]
fn tax_reads_full_accumulator_when_x_is_16_bit() {
    // REP #$20 (16-bit A, X stays 8-bit); SEP #$10 (X=8); LDA #$1234 (A=$1234);
    // REP #$10 (X=16); TAX -> X should be $1234 (full A read, X size by X).
    let code: Vec<u8> = vec![
        0x18, 0xFB,                         // CLC; XCE
        0xC2, 0x20,                         // REP #$20 (16-bit A only)
        0xA9, 0x34, 0x12,                   // LDA #$1234
        0xC2, 0x10,                         // REP #$10 (X 16-bit)
        0xAA,                               // TAX -> X = $1234 (full A)
        0x8E, 0x00, 0x00,                   // STX $0000 (16-bit)
        0x80, 0xFE,
    ];
    let s = run(&code, 3);
    assert_eq!(&s.bus.wram[0..2], &[0x34, 0x12], "TAX read full 16-bit A when X is 16-bit");
}
