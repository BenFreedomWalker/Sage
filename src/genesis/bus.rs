use crate::cpu::m68000::Bus;
use crate::genesis::{MAIN_RAM_SIZE, MAIN_RAM_START};

/// Genesis main-bus map. The cartridge occupies the first 4 MiB; main RAM
/// occupies 0xFF0000..=0xFFFFFF. Unmapped reads return the open-bus value.
#[derive(Debug)]
pub struct GenesisBus {
    rom: Vec<u8>,
    main_ram: Box<[u8; MAIN_RAM_SIZE]>,
}

impl Default for GenesisBus {
    fn default() -> Self {
        Self::new(&[])
    }
}

impl GenesisBus {
    pub fn new(rom: &[u8]) -> Self {
        Self {
            rom: rom.to_vec(),
            main_ram: Box::new([0; MAIN_RAM_SIZE]),
        }
    }

    pub fn read_byte(&self, address: u32) -> Option<u8> {
        if address < 0x40_0000 {
            return self.rom.get(address as usize).copied();
        }
        let offset = address.checked_sub(MAIN_RAM_START)? as usize;
        self.main_ram.get(offset).copied()
    }

    pub fn write_byte(&mut self, address: u32, value: u8) -> bool {
        if address < 0x40_0000 {
            return false;
        }
        let Some(offset) = address.checked_sub(MAIN_RAM_START) else { return false; };
        let Some(byte) = self.main_ram.get_mut(offset as usize) else { return false; };
        *byte = value;
        true
    }

    pub fn rom(&self) -> &[u8] { &self.rom }
    pub fn main_ram(&self) -> &[u8] { self.main_ram.as_slice() }
}

impl Bus for GenesisBus {
    fn read8(&mut self, address: u32) -> u8 {
        self.read_byte(address).unwrap_or(0xFF)
    }

    fn write8(&mut self, address: u32, value: u8) {
        let _ = self.write_byte(address, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cartridge_rom_is_mapped_from_zero_and_read_only() {
        let mut bus = GenesisBus::new(&[0x12, 0x34, 0x56, 0x78]);
        assert_eq!(bus.read_byte(0), Some(0x12));
        assert_eq!(bus.read_byte(3), Some(0x78));
        assert_eq!(bus.read_byte(4), None);
        assert!(!bus.write_byte(0, 0xFF));
        assert_eq!(bus.read_byte(0), Some(0x12));
    }

    #[test]
    fn main_ram_is_mapped_at_ff0000() {
        let mut bus = GenesisBus::default();
        assert!(bus.write_byte(0xFF_0000, 0x5A));
        assert_eq!(bus.read_byte(0xFF_0000), Some(0x5A));
        assert_eq!(bus.read_byte(0xFE_FFFF), None);
        assert_eq!(bus.read_byte(0xFF_FFFF), Some(0));
        assert_eq!(bus.read_byte(0x1_0000_00), None);
    }

    #[test]
    fn bus_interface_returns_open_bus_for_unmapped_addresses() {
        let mut bus = GenesisBus::new(&[0x12]);
        assert_eq!(bus.read8(0), 0x12);
        assert_eq!(bus.read8(1), 0xFF);
        assert_eq!(bus.read8(0xA1_0000), 0xFF);
    }
}
