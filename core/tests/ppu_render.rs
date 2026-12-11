//! PPU rendering regression: set up Mode 1 (4bpp BG1), a tile, a tilemap entry,
//! a CGRAM colour, run a frame, and read back a pixel.

use sneswasm_core::Snes;

fn rom_with(code: &[u8]) -> Vec<u8> {
    let mut rom = vec![0u8; 0x8000];
    rom[..code.len()].copy_from_slice(code);
    rom[0x7FFC] = 0x00;
    rom[0x7FFD] = 0x80;
    rom[0x7FD5] = 0x20;
    let mut sum: u32 = 0;
    for (i, &b) in rom.iter().enumerate() {
        if i == 0x7FDE || i == 0x7FDF || i == 0x7FE0 || i == 0x7FE1 { continue; }
        sum = sum.wrapping_add(b as u32);
    }
    let ck = (sum & 0xFFFF) as u16;
    let inv = ck ^ 0xFFFF;
    rom[0x7FDE] = ck as u8; rom[0x7FDF] = (ck >> 8) as u8;
    rom[0x7FE0] = inv as u8; rom[0x7FE1] = (inv >> 8) as u8;
    rom
}

/// Build a 4bpp tile whose every pixel is colour index 0xA (1010 binary).
/// For 4bpp, colour = bit3..bit0; to make every pixel 0b1010 we set planes 1,3 to
/// all-1 and planes 0,2 to all-0. Tile = 32 bytes, byte addr per the planar layout:
///   plane p byte = tile_base + (p/2)*16 + 2*row + (p%2).
fn tile_4bpp_all(color: u8) -> [u8; 32] {
    let mut t = [0u8; 32];
    for row in 0..8 {
        for bp in 0..4 {
            let fill = if (color >> bp) & 1 != 0 { 0xFF } else { 0x00 };
            let off = (bp / 2) * 16 + 2 * row + (bp % 2);
            t[off] = fill;
        }
    }
    t
}

#[test]
fn renders_a_4bpp_tile_pixel() {
    // Code (native, 16-bit): set up the PPU so BG1 is mode 1 (4bpp), fill a tile
    // at VRAM 0x0000, a tilemap entry at VRAM 0x0000 pointing at tile 0, set a
    // CGRAM colour, enable BG1 on main screen, then loop. We read the framebuffer.
    //
    // Registers (written via STA abs to 0x21xx in bank 0):
    //   0x2105 = 0x01  (mode 1: BG1=4bpp)  -- actually mode 1 sets BG1=4bpp
    //   0x2107 = 0x00  (BG1 screen base 0x0000, size 32x32)
    //   0x210B = 0x00  (BG1 char base 0x0000)
    //   0x212C = 0x01  (main screen = BG1)
    //   0x2100 = 0x0F  (screen on, full brightness)
    // VRAM: write the tile bytes (32) at word addr 0, then the tilemap word at the
    // screen base (0x0000) = tile 0, no flip.
    // CGRAM: colour 0 (backdrop) = black, colour 1 = white.
    let tile = tile_4bpp_all(0x0A); // all pixels = colour index 10 (0xA)
    let mut code: Vec<u8> = Vec::new();
    // CLC; XCE; REP #$30
    code.extend_from_slice(&[0x18, 0xFB, 0xC2, 0x30]);
    // helper: STA abs to a 0x21xx register. We'll inline a subroutine via PHA/PLA? Simpler:
    // set A and write. Use SEP #$20 for 8-bit A to write register bytes easily.
    code.extend_from_slice(&[0xE2, 0x20]); // SEP #$20 (8-bit A)
    // macro: write value to PPU reg via STA $2105 etc. We need A=value then STA abs.
    let wr = |code: &mut Vec<u8>, reg_lo: u8, val: u8| {
        code.push(0xA9); code.push(val);          // LDA #val
        code.push(0x8D); code.push(reg_lo); code.push(0x21); // STA $2100+reg_lo
    };
    wr(&mut code, 0x05, 0x01); // BGMODE = mode 1 (BG1 4bpp)
    wr(&mut code, 0x07, 0x00); // BG1SC base 0, 32x32
    wr(&mut code, 0x0B, 0x00); // BG12NBA = 0 (char base 0)
    wr(&mut code, 0x2C, 0x01); // TM = BG1 on main screen
    wr(&mut code, 0x00, 0x0F); // INIDISP = full brightness, screen on

    // Write VRAM: set VMADD=0, then write the 32 tile bytes via VMDATAL.
    // VMADDL = 0x2116, VMADDH = 0x2117, VMDATAL = 0x2118 (auto-increment after high by default, VMAIN=0).
    // First set VMAIN=0 (0x2115) so increment after high byte.
    wr(&mut code, 0x15, 0x00);
    // VMADD = 0
    wr(&mut code, 0x16, 0x00);
    wr(&mut code, 0x17, 0x00);
    // Now write the tile as 16 words: each word holds two consecutive tile bytes
    // (lo=tile[2i], hi=tile[2i+1]) because VRAM is word-organised.
    for i in 0..16 {
        code.push(0xA9); code.push(tile[2 * i]);                    // LDA #lo
        code.push(0x8D); code.push(0x18); code.push(0x21);         // STA VMDATAL
        code.push(0xA9); code.push(tile[2 * i + 1]);                // LDA #hi
        code.push(0x8D); code.push(0x19); code.push(0x21);         // STA VMDATAH (increments VMADD)
    }
    // Now write the tilemap entry at the screen base (VMADD=0 again, but screen base
    // is also 0x0000 — it was overwritten by tile data! Use a non-overlapping screen
    // base instead: set BG1SC to base 0x0800 (reg 0x07 = 0x02 -> (0x02>>2)&0x1F=0, no).
    // To avoid the tile/tilemap overlap, put the tilemap at 0x0800: BG1SC reg value
    // for base 0x0800 = ((0x0800>>11)&0x1F)<<2 | size = 0x01<<2 = 0x04? base 0x0800
    // = (0x0800/0x800)=1 screen -> (1<<2)=0x04. So reg 0x07 = 0x04.
    wr(&mut code, 0x07, 0x04); // BG1SC = screen at 0x0800
    // VMADD = 0x0400 (word addr of 0x0800 byte)
    wr(&mut code, 0x16, 0x00); // VMADDL = 0x00 (0x0400 lo)
    wr(&mut code, 0x17, 0x04); // VMADDH = 0x04
    // tilemap word = tile 0, priority 0, no flip = 0x0000
    code.push(0xA9); code.push(0x00); code.push(0x8D); code.push(0x18); code.push(0x21);
    code.push(0xA9); code.push(0x00); code.push(0x8D); code.push(0x19); code.push(0x21);
    // Fill the rest of the 32x32 screen with tile 0 too (just write 1023 more words of 0).
    // (Skip — one entry covers the top-left 8x8 cell; we sample pixel (4,4) inside it.)

    // CGRAM: for mode 1, BG1 is the first 4bpp layer (bi=0) whose palette_base is
    // 0, so tile colour 0x0A maps to CGRAM entry 0+0*16+10 = 10. Colour 0 = backdrop
    // (black). Set CGRAM[10] = white (BGR555 0x7FFF).
    // CGADD = 0x2121, CGDATA = 0x2122 (lo then hi).
    code.push(0xA9); code.push(10); code.push(0x8D); code.push(0x21); code.push(0x21); // CGADD=10
    // BGR555 white = 0x7FFF -> lo=0xFF, hi=0x7F
    code.push(0xA9); code.push(0xFF); code.push(0x8D); code.push(0x22); code.push(0x21); // CGDATA lo
    code.push(0xA9); code.push(0x7F); code.push(0x8D); code.push(0x22); code.push(0x21); // CGDATA hi
    // loop forever
    code.extend_from_slice(&[0x80, 0xFE]);

    let rom = rom_with(&code);
    let mut s = Snes::new();
    s.load_rom(&rom).expect("load");
    for _ in 0..3 {
        s.run_frame();
    }
    let mut buf = vec![];
    s.bus.ppu.render_display(&mut buf, 224);
    // pixel (4,4) should be white (the tile is all colour 10 -> CGRAM 10 = white)
    let i = (4 * 256 + 4) * 4;
    let (r, g, b) = (buf[i], buf[i + 1], buf[i + 2]);
    assert!(r > 200 && g > 200 && b > 200, "tile pixel should be white, got ({},{},{})", r, g, b);
}
