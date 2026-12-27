//! Sage emulator core.
//!
//! The initial implementation establishes cartridge handling and hardware
//! boundaries. CPU execution and device emulation are added incrementally.

pub mod cartridge;
pub mod cpu;
pub mod genesis;
pub mod memory;

pub use cartridge::{Cartridge, CartridgeError, GenesisHeader, Region};
