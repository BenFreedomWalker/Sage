//! Shared memory primitives used by console and CPU implementations.

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Ram {
    bytes: Vec<u8>,
}

impl Ram {
    pub fn new(size: usize) -> Self { Self { bytes: vec![0; size] } }
    pub fn len(&self) -> usize { self.bytes.len() }
    pub fn is_empty(&self) -> bool { self.bytes.is_empty() }
    pub fn read(&self, address: usize) -> Option<u8> { self.bytes.get(address).copied() }
    pub fn write(&mut self, address: usize, value: u8) -> bool {
        match self.bytes.get_mut(address) {
            Some(byte) => { *byte = value; true }
            None => false,
        }
    }
    pub fn as_slice(&self) -> &[u8] { &self.bytes }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ram_bounds_are_checked() {
        let mut ram = Ram::new(4);
        assert!(ram.write(3, 0xA5));
        assert_eq!(ram.read(3), Some(0xA5));
        assert!(!ram.write(4, 0));
        assert_eq!(ram.read(4), None);
    }
}
