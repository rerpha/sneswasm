//! sneswasm-run: headless SNES emulator runner for automated testing and debugging.
//!
//!   sneswasm-run --rom FILE [--sav SAV] [--frames N]
//!                [--screen OUT.png] [--input MASK@FROM-TO[;...]]
//!                [--pixel X,Y[;...]]

use sneswasm_core::Snes;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn save_png(path: &str, w: u32, h: u32, rgba: &[u8]) {
    let f = std::fs::File::create(path).expect("create png");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut snes = Snes::new();

    let Some(rom_path) = arg(&args, "--rom") else {
        eprintln!("Usage: sneswasm-run --rom FILE [--frames N] [--screen OUT.png] [--sav SAV]");
        std::process::exit(1);
    };
    let rom = std::fs::read(&rom_path).expect("read rom");
    if let Err(e) = snes.load_rom(&rom) {
        eprintln!("Cannot load ROM: {}", e);
        std::process::exit(1);
    }

    if let Some(sav_path) = arg(&args, "--sav") {
        if let Ok(sav) = std::fs::read(&sav_path) {
            let _ = snes.load_save_data(&sav);
        }
    }

    let frames: u64 = arg(&args, "--frames").map(|f| f.parse().unwrap()).unwrap_or(120);
    let inputs: Vec<(u16, u64, u64)> = arg(&args, "--input")
        .map(|spec| {
            spec.split(';')
                .map(|item| {
                    let (mask, range) = item.split_once('@').expect("--input MASK@FROM-TO");
                    let (a, b) = range.split_once('-').expect("--input MASK@FROM-TO");
                    (u16::from_str_radix(mask.trim_start_matches("0x"), 16).expect("hex mask"), a.parse().unwrap(), b.parse().unwrap())
                })
                .collect()
        })
        .unwrap_or_default();

    for f in 0..frames {
        if !inputs.is_empty() {
            let mask = inputs.iter().filter(|(_, a, b)| (*a..=*b).contains(&f)).fold(0, |m, (k, _, _)| m | k);
            snes.set_buttons(mask, 0xFFF);
        }
        snes.run_frame();
    }

    eprintln!(
        "[sneswasm-run] {} frames, {} instructions, pc={:06x}, unhandled_op={}",
        frames,
        snes.cpu.instructions,
        snes.cpu.next_exec_pc(),
        snes.bus.unhandled_op
    );

    if let Some(spec) = arg(&args, "--pixel") {
        let mut buf = vec![];
        let (w, _) = snes.render(&mut buf);
        for pt in spec.split(';') {
            let (x, y) = pt.split_once(',').expect("--pixel X,Y");
            let (x, y): (usize, usize) = (x.parse().unwrap(), y.parse().unwrap());
            let i = (y * w as usize + x) * 4;
            println!("pixel {},{} = {:02x}{:02x}{:02x}", x, y, buf[i], buf[i + 1], buf[i + 2]);
        }
    }

    if let Some(out) = arg(&args, "--screen") {
        let mut buf = vec![];
        let (w, h) = snes.render(&mut buf);
        save_png(&out, w, h, &buf);
    }
}
