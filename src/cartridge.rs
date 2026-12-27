use std::{fmt, fs, io, path::{Path, PathBuf}};

const HEADER_OFFSET: usize = 0x100;
const HEADER_LENGTH: usize = 0x100;

#[derive(Debug)]
pub enum CartridgeError {
    Io(io::Error),
    TooSmall { size: usize },
}

impl fmt::Display for CartridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "could not read ROM: {error}"),
            Self::TooSmall { size } => write!(f, "ROM is too small ({size} bytes)"),
        }
    }
}

impl std::error::Error for CartridgeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self { Self::Io(error) => Some(error), Self::TooSmall { .. } => None }
    }
}

impl From<io::Error> for CartridgeError {
    fn from(value: io::Error) -> Self { Self::Io(value) }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Region {
    JapanNtsc,
    JapanPal,
    Usa,
    Europe,
    World,
    Unknown(u8),
}

impl fmt::Display for Region {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::JapanNtsc => "Japan (NTSC)",
            Self::JapanPal => "Japan (PAL)",
            Self::Usa => "North America",
            Self::Europe => "Europe",
            Self::World => "World",
            Self::Unknown(_) => "Unknown",
        })
    }
}

#[derive(Clone, Debug)]
pub struct GenesisHeader {
    bytes: [u8; HEADER_LENGTH],
}

impl GenesisHeader {
    fn parse(rom: &[u8]) -> Option<Self> {
        let bytes = rom.get(HEADER_OFFSET..HEADER_OFFSET + HEADER_LENGTH)?;
        let mut header = [0; HEADER_LENGTH];
        header.copy_from_slice(bytes);
        (header.get(0..16)? == b"SEGA MEGA DRIVE ").then_some(Self { bytes: header })
    }

    fn field(&self, start: usize, end: usize) -> String {
        String::from_utf8_lossy(&self.bytes[start..end])
            .trim_matches(|c: char| c == ' ' || c == '\0')
            .to_owned()
    }

    pub fn console_name(&self) -> String { self.field(0x00, 0x10) }
    pub fn domestic_title(&self) -> String { self.field(0x20, 0x50) }
    pub fn overseas_title(&self) -> String { self.field(0x50, 0x80) }
    pub fn serial_number(&self) -> String { self.field(0x80, 0x8E) }
    pub fn checksum(&self) -> u16 {
        u16::from_be_bytes([self.bytes[0x8E], self.bytes[0x8F]])
    }
    pub fn region(&self) -> Region {
        let code = self.field(0xF0, 0x100).to_ascii_uppercase();
        if code.contains('J') {
            if code.contains('U') { Region::JapanNtsc } else { Region::JapanNtsc }
        } else if code.contains('U') {
            Region::Usa
        } else if code.contains('E') {
            Region::Europe
        } else if code.contains('W') {
            Region::World
        } else {
            Region::Unknown(code.as_bytes().first().copied().unwrap_or(0))
        }
    }
}

#[derive(Debug)]
pub struct Cartridge {
    path: PathBuf,
    rom: Vec<u8>,
    genesis_header: Option<GenesisHeader>,
    calculated_checksum: u16,
}

impl Cartridge {
    pub fn load(path: impl AsRef<Path>) -> Result<Self, CartridgeError> {
        let path = path.as_ref().to_path_buf();
        let rom = fs::read(&path)?;
        if rom.len() < HEADER_OFFSET + HEADER_LENGTH {
            return Err(CartridgeError::TooSmall { size: rom.len() });
        }
        let genesis_header = GenesisHeader::parse(&rom);
        let calculated_checksum = rom.get(0x200..).unwrap_or_default()
            .chunks_exact(2)
            .fold(0u16, |sum, word| sum.wrapping_add(u16::from_be_bytes([word[0], word[1]])));
        Ok(Self { path, rom, genesis_header, calculated_checksum })
    }

    pub fn path(&self) -> &Path { &self.path }
    pub fn rom(&self) -> &[u8] { &self.rom }
    pub fn genesis_header(&self) -> Option<&GenesisHeader> { self.genesis_header.as_ref() }
    pub fn calculated_checksum(&self) -> u16 { self.calculated_checksum }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_header_and_checksum() {
        let mut rom = vec![0; 0x204];
        rom[0x100..0x110].copy_from_slice(b"SEGA MEGA DRIVE ");
        rom[0x120..0x12A].copy_from_slice(b"TEST GAME ");
        rom[0x18E..0x190].copy_from_slice(&0x1234u16.to_be_bytes());
        rom[0x1F0..0x1F1].copy_from_slice(b"U");
        rom[0x200..0x204].copy_from_slice(&[0, 1, 0, 2]);
        let header = GenesisHeader::parse(&rom).unwrap();
        assert_eq!(header.domestic_title(), "TEST GAME");
        assert_eq!(header.checksum(), 0x1234);
        assert_eq!(header.region(), Region::Usa);
        let sum = rom[0x200..].chunks_exact(2)
            .fold(0u16, |s, w| s.wrapping_add(u16::from_be_bytes([w[0], w[1]])));
        assert_eq!(sum, 3);
    }

    #[test]
    fn rejects_non_genesis_header() {
        let rom = vec![0; 0x200];
        assert!(GenesisHeader::parse(&rom).is_none());
    }
}
