use std::{env, process};
use sage::Cartridge;

fn main() {
    let mut args = env::args_os();
    let program = args.next().unwrap_or_default();

    let Some(path) = args.next() else {
        eprintln!("Usage: {} <genesis-rom>", program.to_string_lossy());
        process::exit(2);
    };

    if args.next().is_some() {
        eprintln!("Usage: {} <genesis-rom>", program.to_string_lossy());
        process::exit(2);
    }

    match Cartridge::load(path) {
        Ok(cart) => {
            println!("Sage {}", env!("CARGO_PKG_VERSION"));
            println!("ROM: {}", cart.path().display());
            println!("Size: {} bytes", cart.rom().len());
            if let Some(header) = cart.genesis_header() {
                println!("Console: {}", header.console_name());
                println!("Domestic title: {}", header.domestic_title());
                println!("Overseas title: {}", header.overseas_title());
                println!("Serial: {}", header.serial_number());
                println!("Checksum: {:04X} (header {:04X})",
                    cart.calculated_checksum(), header.checksum());
                println!("Region: {}", header.region());
            } else {
                println!("Warning: no recognized Mega Drive header");
            }
        }
        Err(error) => {
            eprintln!("sage: {error}");
            process::exit(1);
        }
    }
}
