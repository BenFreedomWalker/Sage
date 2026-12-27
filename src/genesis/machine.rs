use crate::cpu::m68000::{Bus, CpuFault, M68000};

use super::bus::GenesisBus;

/// A running Mega Drive machine with its cartridge, main bus, and 68000.
#[derive(Debug)]
pub struct GenesisMachine {
    pub cpu: M68000,
    pub bus: GenesisBus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunReport {
    pub instructions: usize,
    pub cycles: u64,
    pub pc: u32,
    pub fault: Option<CpuFault>,
}

impl GenesisMachine {
    pub fn new(rom: &[u8]) -> Self {
        let mut bus = GenesisBus::new(rom);
        let initial_stack_pointer = bus.read32(0);
        let initial_pc = bus.read32(4);

        let mut cpu = M68000::default();
        cpu.reset(initial_stack_pointer, initial_pc);

        Self { cpu, bus }
    }

    /// Execute at most `limit` instructions, stopping at the first CPU fault.
    pub fn run_instructions(&mut self, limit: usize) -> RunReport {
        let mut cycles = 0u64;
        let mut instructions = 0usize;
        let mut fault = None;

        while instructions < limit {
            match self.cpu.step(&mut self.bus) {
                Ok(result) => {
                    cycles += u64::from(result.cycles);
                    instructions += 1;
                }
                Err(error) => {
                    fault = Some(error);
                    break;
                }
            }
        }

        RunReport {
            instructions,
            cycles,
            pc: self.cpu.registers.pc,
            fault,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_vectors_initialize_the_68000_and_execute_rom_code() {
        let mut rom = vec![0; 0x400];
        rom[0..4].copy_from_slice(&0x00FF_FFFC_u32.to_be_bytes());
        rom[4..8].copy_from_slice(&0x0000_0100_u32.to_be_bytes());
        rom[0x100..0x104].copy_from_slice(&[0x70, 0x2A, 0x60, 0xFE]); // MOVEQ #42,D0; BRA.S

        let mut machine = GenesisMachine::new(&rom);
        assert_eq!(machine.cpu.registers.address[7], 0x00FF_FFFC);
        assert_eq!(machine.cpu.registers.pc, 0x100);

        let report = machine.run_instructions(2);
        assert_eq!(report.instructions, 2);
        assert_eq!(report.fault, None);
        assert_eq!(machine.cpu.registers.data[0], 42);
        assert_eq!(report.pc, 0x102);
    }
}
