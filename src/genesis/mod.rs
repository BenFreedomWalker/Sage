//! Mega Drive / Genesis machine-level definitions.

pub const MAIN_RAM_START: u32 = 0xFF_0000;
pub const MAIN_RAM_SIZE: usize = 0x1_0000;
pub const Z80_ADDRESS_SPACE_SIZE: usize = 0x1_0000;
pub const VDP_DATA_PORT: u32 = 0xC0_0000;
pub const VDP_CONTROL_PORT: u32 = 0xC0_0004;

pub mod bus;
pub mod machine;

pub use machine::{GenesisMachine, RunReport};
