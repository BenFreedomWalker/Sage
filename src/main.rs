use std::{env, process};
use sage::{Cartridge, genesis::GenesisMachine};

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

            let mut machine = GenesisMachine::new(cart.rom());
            println!("Reset SP: {:08X}", machine.cpu.registers.address[7]);
            println!("Reset PC: {:08X}", machine.cpu.registers.pc);
            let report = machine.run_instructions(1_000);
            println!("CPU: {} instructions, {} cycles, PC {:08X}",
                report.instructions, report.cycles, report.pc);
            if let Some(fault) = report.fault {
                println!("CPU stopped: {:?}", fault);
            } else {
                println!("CPU reached the instruction limit");
            }
        }
        Err(error) => {
            eprintln!("sage: {error}");
            process::exit(1);
        }
    }
}
