//! PPU sprite (OBJ) rendering regression: set up a single 8x8 4bpp sprite, a
//! CGRAM colour, and confirm a pixel of it shows on screen.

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

fn tile_4bpp_all(color: u8) -> [u8; 32] {
    let mut t = [0u8; 32];
    for row in 0..8 {
        for bp in 0..4 {
            let fill = if (color >> bp) & 1 != 0 { 0xFF } else { 0x00 };
            t[(bp / 2) * 16 + 2 * row + (bp % 2)] = fill;
        }
    }
    t
}

#[test]
fn renders_a_sprite_pixel() {
    let tile = tile_4bpp_all(0x05); // all pixels = colour index 5 (0101)
    let mut code: Vec<u8> = Vec::new();
    code.extend_from_slice(&[0x18, 0xFB, 0xC2, 0x30]); // CLC; XCE; REP #$30
    code.extend_from_slice(&[0xE2, 0x20]);             // SEP #$20 (8-bit A)
    let wr = |c: &mut Vec<u8>, reg: u8, val: u8| {
        c.push(0xA9); c.push(val); c.push(0x8D); c.push(reg); c.push(0x21);
    };
    // OBSEL = 0x00: size 8x8, tile base 0x0000.
    wr(&mut code, 0x01, 0x00); // OBSEL
    wr(&mut code, 0x2C, 0x10); // TM = OBJ on main screen
    wr(&mut code, 0x00, 0x0F); // INIDISP full bright

    // Write the sprite tile at VRAM word 0 (16 words = 32 bytes).
    wr(&mut code, 0x15, 0x00); // VMAIN=0
    wr(&mut code, 0x16, 0x00); // VMADDL=0
    wr(&mut code, 0x17, 0x00); // VMADDH=0
    for i in 0..16 {
        code.push(0xA9); code.push(tile[2 * i]);
        code.push(0x8D); code.push(0x18); code.push(0x21);
        code.push(0xA9); code.push(tile[2 * i + 1]);
        code.push(0x8D); code.push(0x19); code.push(0x21);
    }

    // OAM: write 4 bytes for sprite 0 at OAM addr 0, plus the high table bit.
    // OAMADDR = 0x2102/0x2103, OAMDATA = 0x2104.
    wr(&mut code, 0x02, 0x00); // OAMADDL=0
    wr(&mut code, 0x03, 0x00); // OAMADDH=0
    // X=10, Y=20, tile=0, attr=0 (palette 0, priority 0, no flip)
    wr(&mut code, 0x04, 10);  // X
    wr(&mut code, 0x04, 20);  // Y
    wr(&mut code, 0x04, 0);   // tile
    wr(&mut code, 0x04, 0);   // attr
    // High table byte 0 at OAM addr 0x200: bit0 = X MSB (0). Write 0.
    wr(&mut code, 0x02, 0x00);
    wr(&mut code, 0x03, 0x02); // OAMADDH = 2 (high table region 0x200)
    wr(&mut code, 0x04, 0x00);

    // CGRAM: OBJ palette 0 is at CGRAM 128. Colour 5 -> CGRAM 128+5 = 133.
    wr(&mut code, 0x21, 133); // CGADD=133
    code.push(0xA9); code.push(0xFF); code.push(0x8D); code.push(0x22); code.push(0x21); // lo
    code.push(0xA9); code.push(0x7F); code.push(0x8D); code.push(0x22); code.push(0x21); // hi (white)

    code.extend_from_slice(&[0x80, 0xFE]); // loop

    let rom = rom_with(&code);
    let mut s = Snes::new();
    s.load_rom(&rom).expect("load");
    for _ in 0..3 { s.run_frame(); }
    let mut buf = vec![];
    s.bus.ppu.render_display(&mut buf, 224);
    // sprite at (10,20); sample pixel (14,24) -> inside the 8x8 sprite, should be white.
    let i = (24 * 256 + 14) * 4;
    let (r, g, b) = (buf[i], buf[i + 1], buf[i + 2]);
    assert!(r > 200 && g > 200 && b > 200, "sprite pixel should be white, got ({},{},{})", r, g, b);
    // and a pixel far from any sprite should be the black backdrop. (Unused OAM
    // entries default to X=0,Y=0,tile=0 so the top-left 8x8 is covered by them.)
    let j = (100 * 256 + 100) * 4;
    assert_eq!((buf[j], buf[j + 1], buf[j + 2]), (0, 0, 0), "backdrop stays black");
}
