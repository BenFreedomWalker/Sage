use crate::genesis::{MAIN_RAM_SIZE, MAIN_RAM_START};

/// Initial Genesis address-space model. Device registers are mapped in later
/// stages; unmapped reads currently return the open-bus value supplied here.
#[derive(Debug)]
pub struct GenesisBus {
    main_ram: Box<[u8; MAIN_RAM_SIZE]>,
}

impl Default for GenesisBus {
    fn default() -> Self {
        Self { main_ram: Box::new([0; MAIN_RAM_SIZE]) }
    }
}

impl GenesisBus {
    pub fn read_byte(&self, address: u32) -> Option<u8> {
        let offset = address.checked_sub(MAIN_RAM_START)? as usize;
        self.main_ram.get(offset).copied()
    }

    pub fn write_byte(&mut self, address: u32, value: u8) -> bool {
        let Some(offset) = address.checked_sub(MAIN_RAM_START) else { return false; };
        let Some(byte) = self.main_ram.get_mut(offset as usize) else { return false; };
        *byte = value;
        true
    }

    pub fn main_ram(&self) -> &[u8] { self.main_ram.as_slice() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_ram_is_mapped_at_ff0000() {
        let mut bus = GenesisBus::default();
        assert!(bus.write_byte(0xFF_0000, 0x5A));
        assert_eq!(bus.read_byte(0xFF_0000), Some(0x5A));
        assert_eq!(bus.read_byte(0xFE_FFFF), None);
        assert_eq!(bus.read_byte(0xFF_FFFF), Some(0));
        assert_eq!(bus.read_byte(0x1_0000_00), None);
    }
}
