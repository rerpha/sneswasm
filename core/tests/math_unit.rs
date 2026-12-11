//! 5A22 math unit (multiply/divide) regression: drive the WRMPYA/WRMPYB and
//! WRDIV registers via the CPU and read the results back at 0x4214-0x4217.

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

// Read 0x42xx register (bank 0) into A (8-bit) and STA to WRAM so we can inspect.
fn read_reg(code: &mut Vec<u8>, reg: u8, store_at: u16) {
    code.push(0xAD); code.push(reg); code.push(0x42); // LDA $4200+reg
    code.push(0x8D); code.push((store_at & 0xFF) as u8); code.push((store_at >> 8) as u8);
}

#[test]
fn multiply_and_divide() {
    // CLC; XCE; REP #$30; SEP #$20 (8-bit A for register writes).
    // WRMPYA = 0x42 ($4202), WRMPYB = 0x10 ($4203) -> product 0x0420.
    // Read 0x4216 (RDMPYL) and 0x4217 (RDMPYH) -> expect 0x20, 0x04.
    let mut code: Vec<u8> = vec![0x18, 0xFB, 0xC2, 0x30, 0xE2, 0x20];
    let wr = |c: &mut Vec<u8>, reg: u8, val: u8| {
        c.push(0xA9); c.push(val); c.push(0x8D); c.push(reg); c.push(0x42);
    };
    wr(&mut code, 0x02, 0x42); // WRMPYA = 0x42
    wr(&mut code, 0x03, 0x10); // WRMPYB = 0x10 -> product = 0x0420
    read_reg(&mut code, 0x16, 0x0000); // RDMPYL -> WRAM[0]
    read_reg(&mut code, 0x17, 0x0001); // RDMPYH -> WRAM[1]

    // Divide: WRDIV = 0x1234 (0x4204=0x34, 0x4205=0x12), WRDIVB = 0x10 ($4206)
    // -> quotient 0x0123, remainder 0x0004.
    wr(&mut code, 0x04, 0x34); // WRDIVL
    wr(&mut code, 0x05, 0x12); // WRDIVH
    wr(&mut code, 0x06, 0x10); // WRDIVB -> divide 0x1234 / 0x10
    read_reg(&mut code, 0x14, 0x0002); // RDIVL (quotient lo)
    read_reg(&mut code, 0x15, 0x0003); // RDIVH (quotient hi)
    read_reg(&mut code, 0x16, 0x0004); // RDDIVL (remainder lo)
    read_reg(&mut code, 0x17, 0x0005); // RDDIVH (remainder hi)

    code.extend_from_slice(&[0x80, 0xFE]); // loop

    let rom = rom_with(&code);
    let mut s = Snes::new();
    s.load_rom(&rom).expect("load");
    for _ in 0..3 { s.run_frame(); }
    let w = &s.bus.wram;
    assert_eq!(w[0], 0x20, "multiply product low (0x42*0x10=0x0420)");
    assert_eq!(w[1], 0x04, "multiply product high");
    assert_eq!(w[2], 0x23, "divide quotient low (0x1234/0x10=0x0123)");
    assert_eq!(w[3], 0x01, "divide quotient high");
    assert_eq!(w[4], 0x04, "divide remainder low (0x1234%0x10=4)");
    assert_eq!(w[5], 0x00, "divide remainder high");
}
