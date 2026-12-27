//! Motorola 68000 execution core.
//!
//! The CPU is deliberately kept independent of the Genesis bus so it can be
//! tested in isolation and reused by other 68000-based systems.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Registers {
    pub data: [u32; 8],
    pub address: [u32; 8],
    pub pc: u32,
    pub status: u16,
}

#[derive(Clone, Debug, Default)]
pub struct M68000 {
    pub registers: Registers,
    pub stopped: bool,
}

impl M68000 {
    pub fn reset(&mut self, initial_stack_pointer: u32, initial_pc: u32) {
        self.registers = Registers::default();
        self.registers.address[7] = initial_stack_pointer;
        self.registers.pc = initial_pc;
        self.stopped = false;
    }

    pub fn supervisor(&self) -> bool {
        self.registers.status & 0x2000 != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_loads_initial_stack_and_program_counter() {
        let mut cpu = M68000::default();
        cpu.reset(0x00FF_FF00, 0x0000_0200);
        assert_eq!(cpu.registers.address[7], 0x00FF_FF00);
        assert_eq!(cpu.registers.pc, 0x200);
        assert!(!cpu.stopped);
    }
}
