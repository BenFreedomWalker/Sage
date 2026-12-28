//! Motorola 68000 execution core.
//!
//! The CPU is independent of the Genesis bus. The initial interpreter covers
//! common control-flow and register instructions; unsupported opcodes report
//! an explicit fault rather than silently behaving as NOPs.

pub const FLAG_C: u16 = 1 << 0;
pub const FLAG_V: u16 = 1 << 1;
pub const FLAG_Z: u16 = 1 << 2;
pub const FLAG_N: u16 = 1 << 3;
pub const FLAG_X: u16 = 1 << 4;

pub trait Bus {
    fn read8(&mut self, address: u32) -> u8;
    fn write8(&mut self, address: u32, value: u8);

    fn read16(&mut self, address: u32) -> u16 {
        let high = self.read8(address) as u16;
        let low = self.read8(address.wrapping_add(1)) as u16;
        (high << 8) | low
    }

    fn write16(&mut self, address: u32, value: u16) {
        self.write8(address, (value >> 8) as u8);
        self.write8(address.wrapping_add(1), value as u8);
    }

    fn read32(&mut self, address: u32) -> u32 {
        let high = self.read16(address) as u32;
        let low = self.read16(address.wrapping_add(2)) as u32;
        (high << 16) | low
    }

    fn write32(&mut self, address: u32, value: u32) {
        self.write16(address, (value >> 16) as u16);
        self.write16(address.wrapping_add(2), value as u16);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CpuFault {
    IllegalInstruction { opcode: u16, address: u32 },
    DivisionByZero { opcode: u16, address: u32 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StepResult {
    pub opcode: u16,
    pub cycles: u8,
}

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
    pub usp: u32,
    pub stopped: bool,
}

impl M68000 {
    pub fn reset(&mut self, initial_stack_pointer: u32, initial_pc: u32) {
        self.registers = Registers::default();
        self.usp = 0;
        self.registers.address[7] = initial_stack_pointer;
        self.registers.pc = initial_pc;
        self.registers.status = 0x2700;
        self.stopped = false;
    }

    pub fn supervisor(&self) -> bool {
        self.registers.status & 0x2000 != 0
    }

    pub fn condition_true(&self, condition: u8) -> bool {
        let sr = self.registers.status;
        let c = sr & FLAG_C != 0;
        let v = sr & FLAG_V != 0;
        let z = sr & FLAG_Z != 0;
        let n = sr & FLAG_N != 0;
        match condition & 0x0F {
            0x0 => true,             // T
            0x1 => false,            // F
            0x2 => !c && !z,         // HI
            0x3 => c || z,           // LS
            0x4 => !c,               // CC
            0x5 => c,                // CS
            0x6 => !z,               // NE
            0x7 => z,                // EQ
            0x8 => !v,               // VC
            0x9 => v,                // VS
            0xA => !n,               // PL
            0xB => n,                // MI
            0xC => n == v,           // GE
            0xD => n != v,           // LT
            0xE => !z && n == v,     // GT
            _ => z || n != v,        // LE
        }
    }

    fn fetch16<B: Bus>(&mut self, bus: &mut B) -> u16 {
        let value = bus.read16(self.registers.pc);
        self.registers.pc = self.registers.pc.wrapping_add(2);
        value
    }

    fn push32<B: Bus>(&mut self, bus: &mut B, value: u32) {
        let sp = self.registers.address[7].wrapping_sub(4);
        self.registers.address[7] = sp;
        bus.write32(sp, value);
    }

    fn pop32<B: Bus>(&mut self, bus: &mut B) -> u32 {
        let sp = self.registers.address[7];
        let value = bus.read32(sp);
        self.registers.address[7] = sp.wrapping_add(4);
        value
    }


    fn size_mask(size: u8) -> u32 {
        match size { 1 => 0xFF, 2 => 0xFFFF, _ => u32::MAX }
    }

    fn ea_step(size: u8, register: usize) -> u32 {
        if size == 1 && register == 7 { 2 } else { size as u32 }
    }

    fn set_nz(&mut self, value: u32, size: u8) {
        let mask = Self::size_mask(size);
        let sign = 1u32 << (size * 8 - 1);
        let value = value & mask;
        self.registers.status &= !(FLAG_N | FLAG_Z | FLAG_V | FLAG_C);
        if value == 0 { self.registers.status |= FLAG_Z; }
        if value & sign != 0 { self.registers.status |= FLAG_N; }
    }

    fn fetch32<B: Bus>(&mut self, bus: &mut B) -> u32 {
        let high = self.fetch16(bus) as u32;
        let low = self.fetch16(bus) as u32;
        (high << 16) | low
    }

    fn indexed_address<B: Bus>(&mut self, bus: &mut B, base: u32) -> u32 {
        let extension = self.fetch16(bus);
        let index_reg = ((extension >> 12) & 7) as usize;
        let index = if extension & 0x8000 != 0 {
            self.registers.address[index_reg]
        } else {
            self.registers.data[index_reg]
        };
        let index = if extension & 0x0800 != 0 {
            index
        } else {
            (index as u16 as i16 as i32) as u32
        };
        base.wrapping_add(extension as u8 as i8 as i32 as u32)
            .wrapping_add(index)
    }

    fn control_address<B: Bus>(&mut self, bus: &mut B, mode: u8, reg: usize) -> Result<u32, ()> {
        match mode {
            2 => Ok(self.registers.address[reg]),
            5 => {
                let displacement = self.fetch16(bus) as i16 as i32 as u32;
                Ok(self.registers.address[reg].wrapping_add(displacement))
            }
            6 => {
                let base = self.registers.address[reg];
                Ok(self.indexed_address(bus, base))
            }
            7 => match reg {
                0 => Ok(self.fetch16(bus) as i16 as i32 as u32),
                1 => Ok(self.fetch32(bus)),
                2 => {
                    let base = self.registers.pc;
                    let displacement = self.fetch16(bus) as i16 as i32 as u32;
                    Ok(base.wrapping_add(displacement))
                }
                3 => {
                    let base = self.registers.pc;
                    Ok(self.indexed_address(bus, base))
                }
                _ => Err(()),
            },
            _ => Err(()),
        }
    }

    fn read_ea<B: Bus>(&mut self, bus: &mut B, mode: u8, reg: usize, size: u8)
        -> Result<u32, ()>
    {
        let value = match mode {
            0 => self.registers.data[reg],
            1 => self.registers.address[reg],
            2 => {
                let a = self.registers.address[reg];
                match size { 1 => bus.read8(a) as u32, 2 => bus.read16(a) as u32, _ => bus.read32(a) }
            }
            3 => {
                let a = self.registers.address[reg];
                let v = match size { 1 => bus.read8(a) as u32, 2 => bus.read16(a) as u32, _ => bus.read32(a) };
                self.registers.address[reg] = a.wrapping_add(Self::ea_step(size, reg));
                v
            }
            4 => {
                let a = self.registers.address[reg].wrapping_sub(Self::ea_step(size, reg));
                self.registers.address[reg] = a;
                match size { 1 => bus.read8(a) as u32, 2 => bus.read16(a) as u32, _ => bus.read32(a) }
            }
            5 => {
                let d = self.fetch16(bus) as i16 as i32 as u32;
                let a = self.registers.address[reg].wrapping_add(d);
                match size { 1 => bus.read8(a) as u32, 2 => bus.read16(a) as u32, _ => bus.read32(a) }
            }
            6 => {
                let base = self.registers.address[reg];
                let a = self.indexed_address(bus, base);
                match size { 1 => bus.read8(a) as u32, 2 => bus.read16(a) as u32, _ => bus.read32(a) }
            }
            7 => match reg {
                0 => {
                    let a = self.fetch16(bus) as i16 as i32 as u32;
                    match size { 1 => bus.read8(a) as u32, 2 => bus.read16(a) as u32, _ => return Err(()) }
                }
                1 => {
                    let a = self.fetch32(bus);
                    match size { 1 => bus.read8(a) as u32, 2 => bus.read16(a) as u32, _ => bus.read32(a) }
                }
                2 => {
                    let base = self.registers.pc;
                    let displacement = self.fetch16(bus) as i16 as i32 as u32;
                    let a = base.wrapping_add(displacement);
                    match size { 1 => bus.read8(a) as u32, 2 => bus.read16(a) as u32, _ => bus.read32(a) }
                }
                3 => {
                    let base = self.registers.pc;
                    let a = self.indexed_address(bus, base);
                    match size { 1 => bus.read8(a) as u32, 2 => bus.read16(a) as u32, _ => bus.read32(a) }
                }
                4 => match size { 1 => (self.fetch16(bus) & 0xFF) as u32, 2 => self.fetch16(bus) as u32, _ => self.fetch32(bus) },
                _ => return Err(()),
            },
            _ => return Err(()),
        };
        Ok(value & Self::size_mask(size))
    }

    fn write_ea<B: Bus>(&mut self, bus: &mut B, mode: u8, reg: usize, size: u8, value: u32)
        -> Result<(), ()>
    {
        let mask = Self::size_mask(size);
        let value = value & mask;
        match mode {
            0 => self.registers.data[reg] = (self.registers.data[reg] & !mask) | value,
            1 => self.registers.address[reg] = if size == 2 { (value as u16 as i16 as i32) as u32 } else { value },
            2 | 3 | 4 => {
                let a = if mode == 4 {
                    let a = self.registers.address[reg].wrapping_sub(Self::ea_step(size, reg));
                    self.registers.address[reg] = a;
                    a
                } else { self.registers.address[reg] };
                match size { 1 => bus.write8(a, value as u8), 2 => bus.write16(a, value as u16), _ => bus.write32(a, value) }
                if mode == 3 {
                    self.registers.address[reg] = a.wrapping_add(Self::ea_step(size, reg));
                }
            }
            5 => {
                let d = self.fetch16(bus) as i16 as i32 as u32;
                let a = self.registers.address[reg].wrapping_add(d);
                match size { 1 => bus.write8(a, value as u8), 2 => bus.write16(a, value as u16), _ => bus.write32(a, value) }
            }
            6 => {
                let base = self.registers.address[reg];
                let a = self.indexed_address(bus, base);
                match size { 1 => bus.write8(a, value as u8), 2 => bus.write16(a, value as u16), _ => bus.write32(a, value) }
            }
            7 => match reg {
                0 => {
                    let a = self.fetch16(bus) as i16 as i32 as u32;
                    if size == 1 { bus.write8(a, value as u8); }
                    else if size == 2 { bus.write16(a, value as u16); }
                    else { return Err(()); }
                }
                1 => {
                    let a = self.fetch32(bus);
                    match size { 1 => bus.write8(a, value as u8), 2 => bus.write16(a, value as u16), _ => bus.write32(a, value) }
                }
                _ => return Err(()),
            },
            _ => return Err(()),
        }
        Ok(())
    }

    fn arithmetic_flags(&mut self, lhs: u32, rhs: u32, result: u32, size: u8, subtract: bool, affect_extend: bool) {
        let mask = Self::size_mask(size);
        let sign = 1u32 << (size * 8 - 1);
        let lhs = lhs & mask;
        let rhs = rhs & mask;
        let result = result & mask;
        let mut flags = 0;
        if result == 0 { flags |= FLAG_Z; }
        if result & sign != 0 { flags |= FLAG_N; }
        if subtract {
            if rhs > lhs { flags |= FLAG_C; }
            if ((lhs ^ rhs) & (lhs ^ result) & sign) != 0 { flags |= FLAG_V; }
        } else {
            if (lhs as u64 + rhs as u64) > mask as u64 { flags |= FLAG_C; }
            if (!(lhs ^ rhs) & (lhs ^ result) & sign) != 0 { flags |= FLAG_V; }
        }
        let old_x = self.registers.status & FLAG_X;
        self.registers.status = (self.registers.status & !(FLAG_N | FLAG_Z | FLAG_V | FLAG_C | FLAG_X)) | flags;
        if !affect_extend { self.registers.status |= old_x; }
        else if flags & FLAG_C != 0 { self.registers.status |= FLAG_X; }
    }

    fn set_nz_long(&mut self, value: u32) {
        self.registers.status &= !(FLAG_N | FLAG_Z | FLAG_V | FLAG_C);
        if value == 0 {
            self.registers.status |= FLAG_Z;
        }
        if value & 0x8000_0000 != 0 {
            self.registers.status |= FLAG_N;
        }
    }

    /// Execute one instruction and return its base 68000 cycle count.
    pub fn step<B: Bus>(&mut self, bus: &mut B) -> Result<StepResult, CpuFault> {
        if self.stopped {
            return Ok(StepResult { opcode: 0x4E72, cycles: 4 });
        }

        let address = self.registers.pc;
        let opcode = self.fetch16(bus);

        let cycles = if opcode == 0x4E73 {
            // RTE: restore the saved status register and program counter.
            if !self.supervisor() {
                return Err(CpuFault::IllegalInstruction { opcode, address });
            }
            let sp = self.registers.address[7];
            let restored_status = bus.read16(sp);
            let restored_pc = bus.read32(sp.wrapping_add(2));
            self.registers.address[7] = sp.wrapping_add(6);
            self.registers.status = restored_status;
            self.registers.pc = restored_pc;
            20
        } else if opcode & 0xFFC0 == 0x40C0 {
            // MOVE SR,<ea>.
            let mode = ((opcode >> 3) & 7) as u8;
            let register = (opcode & 7) as usize;
            let valid = mode == 0 || matches!(mode, 2..=6) || (mode == 7 && register <= 1);
            if !valid {
                return Err(CpuFault::IllegalInstruction { opcode, address });
            }
            self.write_ea(bus, mode, register, 2, self.registers.status as u32)
                .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
            if mode == 0 { 6 } else { 8 }
        } else if opcode & 0xFFC0 == 0x44C0 || opcode & 0xFFC0 == 0x46C0 {
            // MOVE <ea>,CCR / MOVE <ea>,SR.
            let to_status = opcode & 0x0200 != 0;
            let mode = ((opcode >> 3) & 7) as u8;
            let register = (opcode & 7) as usize;
            let valid = mode == 0 || matches!(mode, 2..=6) || (mode == 7 && register <= 4);
            if !valid || (to_status && !self.supervisor()) {
                return Err(CpuFault::IllegalInstruction { opcode, address });
            }
            let value = self.read_ea(bus, mode, register, 2)
                .map_err(|_| CpuFault::IllegalInstruction { opcode, address })? as u16;
            if to_status {
                self.registers.status = value;
            } else {
                self.registers.status = (self.registers.status & 0xFF00) | (value & 0x00FF);
            }
            12
        } else if opcode & 0xF138 == 0xB108 {
            // CMPM: compare (Ay)+ with (Ax)+; X is unaffected.
            let size_code = ((opcode >> 6) & 3) as u8;
            if size_code == 3 { return Err(CpuFault::IllegalInstruction { opcode, address }); }
            let size = 1u8 << size_code;
            let source_reg = (opcode & 7) as usize;
            let dest_reg = ((opcode >> 9) & 7) as usize;
            let source_address = self.registers.address[source_reg];
            let source = match size { 1 => bus.read8(source_address) as u32, 2 => bus.read16(source_address) as u32, _ => bus.read32(source_address) };
            self.registers.address[source_reg] = source_address.wrapping_add(Self::ea_step(size, source_reg));
            let dest_address = self.registers.address[dest_reg];
            let destination = match size { 1 => bus.read8(dest_address) as u32, 2 => bus.read16(dest_address) as u32, _ => bus.read32(dest_address) };
            self.registers.address[dest_reg] = dest_address.wrapping_add(Self::ea_step(size, dest_reg));
            let result = destination.wrapping_sub(source) & Self::size_mask(size);
            self.arithmetic_flags(destination, source, result, size, true, false);
            12
        } else if opcode & 0xF130 == 0xD100 || opcode & 0xF130 == 0x9100 {
            let subtract = opcode & 0xF000 == 0x9000;
            let size_code = ((opcode >> 6) & 3) as u8;
            if size_code == 3 { return Err(CpuFault::IllegalInstruction { opcode, address }); }
            let size = 1u8 << size_code;
            let source_reg = (opcode & 7) as usize;
            let dest_reg = ((opcode >> 9) & 7) as usize;
            let memory = opcode & 8 != 0;
            let (source, destination) = if memory {
                let sa = self.registers.address[source_reg].wrapping_sub(Self::ea_step(size, source_reg));
                self.registers.address[source_reg] = sa;
                let source = match size { 1 => bus.read8(sa) as u32, 2 => bus.read16(sa) as u32, _ => bus.read32(sa) };
                let da = self.registers.address[dest_reg].wrapping_sub(Self::ea_step(size, dest_reg));
                self.registers.address[dest_reg] = da;
                let destination = match size { 1 => bus.read8(da) as u32, 2 => bus.read16(da) as u32, _ => bus.read32(da) };
                (source, destination)
            } else {
                (self.registers.data[source_reg] & Self::size_mask(size), self.registers.data[dest_reg] & Self::size_mask(size))
            };
            let x = u32::from(self.registers.status & FLAG_X != 0);
            let old_zero = self.registers.status & FLAG_Z != 0;
            let mask = Self::size_mask(size);
            let result = if subtract { destination.wrapping_sub(source).wrapping_sub(x) & mask } else { destination.wrapping_add(source).wrapping_add(x) & mask };
            let sign = 1u32 << (size * 8 - 1);
            let carry = if subtract { (destination as u64) < source as u64 + x as u64 } else { destination as u64 + source as u64 + x as u64 > mask as u64 };
            let overflow = if subtract { ((destination ^ source) & (destination ^ result) & sign) != 0 } else { (!(destination ^ source) & (destination ^ result) & sign) != 0 };
            self.registers.status &= !(FLAG_N | FLAG_Z | FLAG_V | FLAG_C | FLAG_X);
            if result & sign != 0 { self.registers.status |= FLAG_N; }
            if result == 0 && old_zero { self.registers.status |= FLAG_Z; }
            if overflow { self.registers.status |= FLAG_V; }
            if carry { self.registers.status |= FLAG_C | FLAG_X; }
            if memory {
                let da = self.registers.address[dest_reg];
                match size { 1 => bus.write8(da, result as u8), 2 => bus.write16(da, result as u16), _ => bus.write32(da, result) }
                18
            } else {
                self.registers.data[dest_reg] = (self.registers.data[dest_reg] & !mask) | result;
                4
            }
        } else if opcode & 0xF1F0 == 0xC100 || opcode & 0xF1F0 == 0x8100 {
            let subtract = opcode & 0xF000 == 0x8000;
            let source_reg = (opcode & 7) as usize;
            let dest_reg = ((opcode >> 9) & 7) as usize;
            let memory = opcode & 8 != 0;
            let (source, destination) = if memory {
                let sa = self.registers.address[source_reg].wrapping_sub(Self::ea_step(1, source_reg));
                self.registers.address[source_reg] = sa;
                let source = bus.read8(sa) as u32;
                let da = self.registers.address[dest_reg].wrapping_sub(Self::ea_step(1, dest_reg));
                self.registers.address[dest_reg] = da;
                (source, bus.read8(da) as u32)
            } else {
                (self.registers.data[source_reg] & 0xFF, self.registers.data[dest_reg] & 0xFF)
            };
            let x = u32::from(self.registers.status & FLAG_X != 0);
            let old_zero = self.registers.status & FLAG_Z != 0;
            let (result, carry) = if subtract {
                let binary = destination as i32 - source as i32 - x as i32;
                let mut adjusted = binary;
                if (destination & 15) as i32 - (source & 15) as i32 - (x as i32) < 0 { adjusted -= 6; }
                let borrow = adjusted < 0;
                if borrow { adjusted -= 0x60; }
                (adjusted as u8, borrow)
            } else {
                let mut adjusted = destination + source + x;
                if (destination & 15) + (source & 15) + x > 9 { adjusted += 6; }
                let carry = adjusted > 0x99;
                if carry { adjusted += 0x60; }
                (adjusted as u8, carry)
            };
            self.registers.status &= !(FLAG_N | FLAG_Z | FLAG_V | FLAG_C | FLAG_X);
            if result & 0x80 != 0 { self.registers.status |= FLAG_N; }
            if result == 0 && old_zero { self.registers.status |= FLAG_Z; }
            if carry { self.registers.status |= FLAG_C | FLAG_X; }
            if memory { bus.write8(self.registers.address[dest_reg], result); 18 }
            else { self.registers.data[dest_reg] = (self.registers.data[dest_reg] & 0xFFFF_FF00) | result as u32; 6 }
        } else if opcode & 0xC000 == 0x0000
            && matches!((opcode >> 12) & 0xF, 1 | 2 | 3)
        {
            // MOVE.B / MOVE.L / MOVE.W, including MOVEA destinations.
            let size = match opcode >> 12 { 1 => 1, 2 => 4, _ => 2 };
            let sm = ((opcode >> 3) & 7) as u8;
            let sr = (opcode & 7) as usize;
            let dm = ((opcode >> 6) & 7) as u8;
            let dr = ((opcode >> 9) & 7) as usize;
            let source_valid = match sm { 0 => true, 1 => size != 1, 2..=6 => true, 7 => matches!(sr, 0 | 1 | 2 | 3 | 4), _ => false };
            let dest_valid = match dm { 0 | 2 | 3 | 4 | 5 | 6 => true, 1 => size != 1, 7 => dr <= 1, _ => false };
            if !source_valid || !dest_valid {
                return Err(CpuFault::IllegalInstruction { opcode, address });
            }
            let value = self.read_ea(bus, sm, sr, size)
                .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
            self.write_ea(bus, dm, dr, size, value)
                .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
            if dm != 1 { self.set_nz(value, size); }
            4
        } else if opcode & 0xF000 == 0x0000
            && matches!((opcode >> 8) & 0x0F, 0x0 | 0x2 | 0x4 | 0x6 | 0xA | 0xC)
        {
            // Immediate arithmetic and logical operations.
            let operation = ((opcode >> 8) & 0x0F) as u8;
            let size = match (opcode >> 6) & 3 {
                0 => 1,
                1 => 2,
                2 => 4,
                _ => return Err(CpuFault::IllegalInstruction { opcode, address }),
            };
            let mode = ((opcode >> 3) & 7) as u8;
            let reg = (opcode & 7) as usize;
            let valid_ea = match mode {
                0 | 2..=6 => true,
                7 => reg <= 1,
                _ => false,
            };
            if !valid_ea {
                return Err(CpuFault::IllegalInstruction { opcode, address });
            }
            let immediate = match size {
                1 => (self.fetch16(bus) & 0xFF) as u32,
                2 => self.fetch16(bus) as u32,
                _ => self.fetch32(bus),
            };
            let destination = self.read_ea(bus, mode, reg, size)
                .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
            let mask = Self::size_mask(size);
            let result = match operation {
                0x0 => destination | immediate,
                0x2 => destination & immediate,
                0x4 | 0xC => destination.wrapping_sub(immediate),
                0x6 => destination.wrapping_add(immediate),
                0xA => destination ^ immediate,
                _ => unreachable!(),
            } & mask;
            if operation == 0x4 || operation == 0x6 || operation == 0xC {
                self.arithmetic_flags(
                    destination,
                    immediate,
                    result,
                    size,
                    operation == 0x4 || operation == 0xC,
                    operation != 0xC,
                );
            } else {
                self.set_nz(result, size);
            }
            if operation != 0xC {
                self.write_ea(bus, mode, reg, size, result)
                    .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
            }
            if mode == 0 { 8 } else { 12 }
        } else if opcode & 0xF0F8 == 0x50C8 {
            // DBcc Dn, displacement: decrement low word only when condition is false.
            let condition = ((opcode >> 8) & 0x0F) as u8;
            let register = (opcode & 7) as usize;
            let displacement = self.fetch16(bus) as i16 as i32;
            if self.condition_true(condition) {
                12
            } else {
                let counter = (self.registers.data[register] as u16).wrapping_sub(1);
                self.registers.data[register] =
                    (self.registers.data[register] & 0xFFFF_0000) | counter as u32;
                if counter != 0xFFFF {
                    self.registers.pc = self.registers.pc.wrapping_add(displacement as u32);
                    10
                } else {
                    14
                }
            }
        } else if opcode & 0xF0C0 == 0x50C0 {
            // Scc: store FF when the selected condition is true, otherwise 00.
            let condition = ((opcode >> 8) & 0x0F) as u8;
            let mode = ((opcode >> 3) & 7) as u8;
            let register = (opcode & 7) as usize;
            let valid = mode == 0 || matches!(mode, 2..=6) || (mode == 7 && register <= 1);
            if !valid {
                return Err(CpuFault::IllegalInstruction { opcode, address });
            }
            let value = if self.condition_true(condition) { 0xFF } else { 0 };
            self.write_ea(bus, mode, register, 1, value)
                .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
            if mode == 0 { 4 } else { 8 }
        } else if opcode & 0xF1C0 == 0xC0C0 || opcode & 0xF1C0 == 0xC1C0 {
            // MULU.W / MULS.W.
            let signed = opcode & 0x0100 != 0;
            let destination = ((opcode >> 9) & 7) as usize;
            let mode = ((opcode >> 3) & 7) as u8;
            let register = (opcode & 7) as usize;
            let valid = mode == 0 || matches!(mode, 2..=6) || (mode == 7 && register <= 4);
            if !valid { return Err(CpuFault::IllegalInstruction { opcode, address }); }
            let source = self.read_ea(bus, mode, register, 2)
                .map_err(|_| CpuFault::IllegalInstruction { opcode, address })? as u16;
            let product = if signed {
                (self.registers.data[destination] as u16 as i16 as i32)
                    .wrapping_mul(source as i16 as i32) as u32
            } else {
                (self.registers.data[destination] as u16 as u32) * source as u32
            };
            self.registers.data[destination] = product;
            self.set_nz_long(product);
            70
        } else if opcode & 0xF1C0 == 0x80C0 || opcode & 0xF1C0 == 0x81C0 {
            // DIVU.W / DIVS.W.
            let signed = opcode & 0x0100 != 0;
            let destination = ((opcode >> 9) & 7) as usize;
            let mode = ((opcode >> 3) & 7) as u8;
            let register = (opcode & 7) as usize;
            let valid = mode == 0 || matches!(mode, 2..=6) || (mode == 7 && register <= 4);
            if !valid { return Err(CpuFault::IllegalInstruction { opcode, address }); }
            let divisor = self.read_ea(bus, mode, register, 2)
                .map_err(|_| CpuFault::IllegalInstruction { opcode, address })? as u16;
            if divisor == 0 { return Err(CpuFault::DivisionByZero { opcode, address }); }
            let dividend = self.registers.data[destination];
            let mut overflow = false;
            let packed = if signed {
                let quotient = (dividend as i32 as i64) / (divisor as i16 as i64);
                let remainder = (dividend as i32 as i64) % (divisor as i16 as i64);
                if quotient < i16::MIN as i64 || quotient > i16::MAX as i64 {
                    overflow = true;
                    dividend
                } else {
                    ((remainder as i16 as u16 as u32) << 16) | quotient as i16 as u16 as u32
                }
            } else {
                let quotient = dividend as u64 / divisor as u64;
                let remainder = dividend as u64 % divisor as u64;
                if quotient > u16::MAX as u64 {
                    overflow = true;
                    dividend
                } else {
                    ((remainder as u32) << 16) | quotient as u32
                }
            };
            self.registers.status &= !(FLAG_N | FLAG_V | FLAG_C);
            if overflow {
                self.registers.status |= FLAG_V;
            } else {
                self.registers.data[destination] = packed;
                self.registers.status &= !FLAG_Z;
                if packed as u16 == 0 { self.registers.status |= FLAG_Z; }
                if packed & 0x8000 != 0 { self.registers.status |= FLAG_N; }
            }
            140
        } else if opcode & 0xF1F8 == 0xC140
            || opcode & 0xF1F8 == 0xC148
            || opcode & 0xF1F8 == 0xC188
        {
            // EXG: exchange data/data, address/address, or data/address registers.
            let x = ((opcode >> 9) & 7) as usize;
            let y = (opcode & 7) as usize;
            match opcode & 0xF1F8 {
                0xC140 => self.registers.data.swap(x, y),
                0xC148 => self.registers.address.swap(x, y),
                0xC188 => {
                    let value = self.registers.data[x];
                    self.registers.data[x] = self.registers.address[y];
                    self.registers.address[y] = value;
                }
                _ => unreachable!(),
            }
            6
        } else if matches!(opcode >> 12, 0x9 | 0xB | 0xD)
            && matches!((opcode >> 6) & 7, 3 | 7)
        {
            // ADDA, SUBA, CMPA: address arithmetic always operates at 32 bits.
            let family = (opcode >> 12) as u8;
            let destination = ((opcode >> 9) & 7) as usize;
            let opmode = ((opcode >> 6) & 7) as u8;
            let source_mode = ((opcode >> 3) & 7) as u8;
            let source_reg = (opcode & 7) as usize;
            let source_size = if opmode == 3 { 2 } else { 4 };
            let valid = match source_mode {
                0..=6 => true,
                7 => source_reg <= 4,
                _ => false,
            };
            if !valid {
                return Err(CpuFault::IllegalInstruction { opcode, address });
            }
            let mut source = self.read_ea(bus, source_mode, source_reg, source_size)
                .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
            if source_size == 2 {
                source = (source as u16 as i16 as i32) as u32;
            }
            let destination_value = self.registers.address[destination];
            let result = match family {
                0x9 | 0xB => destination_value.wrapping_sub(source),
                0xD => destination_value.wrapping_add(source),
                _ => unreachable!(),
            };
            if family == 0xB {
                self.arithmetic_flags(destination_value, source, result, 4, true, false);
            } else {
                self.registers.address[destination] = result;
            }
            if source_mode == 0 { 8 } else { 8 }
        } else if matches!(opcode >> 12, 0x8 | 0x9 | 0xB | 0xC | 0xD) {
            let family = (opcode >> 12) as u8;
            let data_reg = ((opcode >> 9) & 7) as usize;
            let opmode = ((opcode >> 6) & 7) as u8;
            let ea_mode = ((opcode >> 3) & 7) as u8;
            let ea_reg = (opcode & 7) as usize;
            let compare = family == 0xB;
            let reverse = opmode >= 4;
            let size = match opmode & 3 {
                0 => 1, 1 => 2, 2 => 4,
                _ => return Err(CpuFault::IllegalInstruction { opcode, address }),
            };
            let valid_ea = match ea_mode {
                0 => true, 1 => size != 1 && !compare,
                2..=6 => true, 7 => ea_reg <= 1, _ => false,
            };
            if !valid_ea || (reverse && compare) {
                return Err(CpuFault::IllegalInstruction { opcode, address });
            }
            let mask = Self::size_mask(size);
            let (lhs, rhs) = if reverse {
                let lhs = self.read_ea(bus, ea_mode, ea_reg, size)
                    .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
                (lhs, self.registers.data[data_reg] & mask)
            } else {
                let rhs = self.read_ea(bus, ea_mode, ea_reg, size)
                    .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
                (self.registers.data[data_reg] & mask, rhs)
            };
            let subtract = family == 0x9 || compare;
            let result = match family {
                0x8 => lhs | rhs,
                0x9 | 0xB => lhs.wrapping_sub(rhs),
                0xC => lhs & rhs,
                0xD => lhs.wrapping_add(rhs),
                _ => unreachable!(),
            } & mask;
            if compare {
                self.arithmetic_flags(lhs, rhs, result, size, true, false);
            } else {
                if reverse {
                    self.write_ea(bus, ea_mode, ea_reg, size, result)
                        .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
                } else {
                    self.registers.data[data_reg] = (self.registers.data[data_reg] & !mask) | result;
                }
                if family == 0x9 || family == 0xD {
                    self.arithmetic_flags(lhs, rhs, result, size, subtract, true);
                } else {
                    self.set_nz(result, size);
                }
            }
            if ea_mode == 0 { 4 } else { 8 }
        } else if opcode & 0xF000 == 0xE000 {
            // Register shifts/rotates and one-bit memory shifts.
            let memory_form = opcode & 0x00C0 == 0x00C0;
            let (size, mode, reg, kind, left, count) = if memory_form {
                let mode = ((opcode >> 3) & 7) as u8;
                let reg = (opcode & 7) as usize;
                if !(matches!(mode, 2..=6) || (mode == 7 && reg <= 1)) {
                    return Err(CpuFault::IllegalInstruction { opcode, address });
                }
                let operation = ((opcode >> 9) & 7) as u8;
                (2, mode, reg, operation >> 1, operation & 1 != 0, 1)
            } else {
                let size = match (opcode >> 6) & 3 {
                    0 => 1, 1 => 2, 2 => 4,
                    _ => return Err(CpuFault::IllegalInstruction { opcode, address }),
                };
                let count = if opcode & 0x20 != 0 {
                    (self.registers.data[((opcode >> 9) & 7) as usize] & 63) as u8
                } else {
                    let encoded = ((opcode >> 9) & 7) as u8;
                    if encoded == 0 { 8 } else { encoded }
                };
                (size, 0, 0, ((opcode >> 3) & 3) as u8,
                 opcode & 0x0100 != 0, count)
            };
            let mask = Self::size_mask(size);
            let sign = 1u32 << (size * 8 - 1);
            let old_x = self.registers.status & FLAG_X != 0;
            let data_reg = (opcode & 7) as usize;
            let ea_pc = self.registers.pc;
            let ea_address = self.registers.address[reg];
            let mut value = if memory_form {
                self.read_ea(bus, mode, reg, size)
                    .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?
            } else {
                self.registers.data[data_reg] & mask
            };
            if memory_form {
                // Rewind EA side effects so the write resolves the same address once.
                self.registers.pc = ea_pc;
                self.registers.address[reg] = ea_address;
            }
            let mut extend = old_x;
            let mut carry = false;
            let mut overflow = false;
            for _ in 0..count {
                let old_sign = value & sign != 0;
                let outgoing = if left { value & sign != 0 } else { value & 1 != 0 };
                value = match kind {
                    0 => if left { (value << 1) & mask } else { (value >> 1) | (value & sign) },
                    1 => if left { (value << 1) & mask } else { value >> 1 },
                    2 => {
                        let incoming = extend as u32;
                        let next = if left { ((value << 1) | incoming) & mask }
                                   else { (value >> 1) | ((incoming << (size * 8 - 1)) & mask) };
                        extend = outgoing;
                        next
                    }
                    _ => if left { ((value << 1) | outgoing as u32) & mask }
                         else { (value >> 1) | ((outgoing as u32) * sign) },
                };
                if kind == 0 && left && old_sign != (value & sign != 0) {
                    overflow = true;
                }
                carry = outgoing;
                if kind != 3 { extend = outgoing; }
            }
            let mut flags = self.registers.status & !(FLAG_N | FLAG_Z | FLAG_V | FLAG_C);
            if value == 0 { flags |= FLAG_Z; }
            if value & sign != 0 { flags |= FLAG_N; }
            if count != 0 && carry { flags |= FLAG_C; }
            if overflow { flags |= FLAG_V; }
            if kind != 3 && count != 0 {
                flags &= !FLAG_X;
                if extend { flags |= FLAG_X; }
            }
            if kind == 2 && count == 0 && old_x { flags |= FLAG_C; }
            self.registers.status = flags;
            if memory_form {
                self.write_ea(bus, mode, reg, size, value)
                    .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
            } else {
                self.registers.data[data_reg] =
                    (self.registers.data[data_reg] & !mask) | (value & mask);
            }
            if memory_form { 8 } else { 6 + count * 2 }
        } else if opcode & 0xFFF8 == 0x4840 {
            // SWAP Dn: exchange the high and low words.
            let register = (opcode & 7) as usize;
            let value = self.registers.data[register].rotate_left(16);
            self.registers.data[register] = value;
            self.set_nz_long(value);
            4
        } else if opcode & 0xFFF8 == 0x4880 || opcode & 0xFFF8 == 0x48C0 {
            // EXT.W / EXT.L: sign-extend byte to word or word to long.
            let register = (opcode & 7) as usize;
            let long_form = opcode & 0x0040 != 0;
            let value = if !long_form {
                let word = self.registers.data[register] as u8 as i8 as i16 as u16;
                self.registers.data[register] =
                    (self.registers.data[register] & 0xFFFF_0000) | word as u32;
                word as u32
            } else {
                let long = self.registers.data[register] as u16 as i16 as i32 as u32;
                self.registers.data[register] = long;
                long
            };
            self.set_nz(value, if long_form { 4 } else { 2 });
            4
        } else if opcode & 0xFFC0 == 0x4800 {
            // NBCD: decimal negate with the extend bit as the incoming borrow.
            let mode = ((opcode >> 3) & 7) as u8;
            let register = (opcode & 7) as usize;
            let valid = mode == 0 || matches!(mode, 2..=6) || (mode == 7 && register <= 1);
            if !valid {
                return Err(CpuFault::IllegalInstruction { opcode, address });
            }
            let source = self.read_ea(bus, mode, register, 1)
                .map_err(|_| CpuFault::IllegalInstruction { opcode, address })? as u8;
            let extend = (self.registers.status & FLAG_X != 0) as u8;
            let low = 0i16 - (source & 0x0F) as i16 - extend as i16;
            let mut high = 0i16 - (source >> 4) as i16;
            if low < 0 { high -= 1; }
            let borrow = high < 0;
            let adjusted_low = if low < 0 { low - 6 } else { low };
            let adjusted_high = if borrow { high - 6 } else { high };
            let result = (((adjusted_high as u8) << 4) | (adjusted_low as u8 & 0x0F)) as u8;
            self.write_ea(bus, mode, register, 1, result as u32)
                .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
            let old_zero = self.registers.status & FLAG_Z != 0;
            let mut flags = self.registers.status & !(FLAG_N | FLAG_Z | FLAG_V | FLAG_C | FLAG_X);
            if result & 0x80 != 0 { flags |= FLAG_N; }
            if result == 0 && old_zero { flags |= FLAG_Z; }
            if borrow { flags |= FLAG_C | FLAG_X; }
            self.registers.status = flags;
            if mode == 0 { 6 } else { 8 }
        } else if opcode & 0xFB80 == 0x4880 {
            // MOVEM: transfer a register mask to or from memory.
            let memory_to_registers = opcode & 0x0400 != 0;
            let size = if opcode & 0x0040 != 0 { 4u32 } else { 2u32 };
            let mode = ((opcode >> 3) & 7) as u8;
            let ea_reg = (opcode & 7) as usize;
            let valid = if memory_to_registers {
                matches!(mode, 2 | 3 | 5 | 6) || (mode == 7 && ea_reg <= 3)
            } else {
                matches!(mode, 2 | 4 | 5 | 6) || (mode == 7 && ea_reg <= 1)
            };
            if !valid {
                return Err(CpuFault::IllegalInstruction { opcode, address });
            }
            let register_mask = self.fetch16(bus);
            let predecrement = !memory_to_registers && mode == 4;
            let postincrement = memory_to_registers && mode == 3;
            let mut effective_address = match mode {
                2 | 3 | 4 => self.registers.address[ea_reg],
                5 => {
                    let displacement = self.fetch16(bus) as i16 as i32 as u32;
                    self.registers.address[ea_reg].wrapping_add(displacement)
                }
                6 => {
                    let base = self.registers.address[ea_reg];
                    self.indexed_address(bus, base)
                }
                7 => match ea_reg {
                    0 => self.fetch16(bus) as i16 as i32 as u32,
                    1 => self.fetch32(bus),
                    2 if memory_to_registers => {
                        let base = self.registers.pc;
                        let displacement = self.fetch16(bus) as i16 as i32 as u32;
                        base.wrapping_add(displacement)
                    }
                    3 if memory_to_registers => {
                        let base = self.registers.pc;
                        self.indexed_address(bus, base)
                    }
                    _ => return Err(CpuFault::IllegalInstruction { opcode, address }),
                },
                _ => return Err(CpuFault::IllegalInstruction { opcode, address }),
            };

            let mut transfers = 0u8;
            if memory_to_registers {
                for register in 0..16 {
                    if register_mask & (1 << register) == 0 { continue; }
                    let value = if size == 2 {
                        bus.read16(effective_address) as i16 as i32 as u32
                    } else {
                        bus.read32(effective_address)
                    };
                    if register < 8 {
                        self.registers.data[register] = value;
                    } else {
                        self.registers.address[register - 8] = value;
                    }
                    effective_address = effective_address.wrapping_add(size);
                    transfers = transfers.saturating_add(1);
                }
                if postincrement {
                    self.registers.address[ea_reg] = effective_address;
                }
            } else {
                let snapshot = self.registers;
                for bit in 0..16 {
                    let register = if predecrement { 15 - bit } else { bit };
                    if register_mask & (1 << bit) == 0 { continue; }
                    let value = if register < 8 {
                        snapshot.data[register]
                    } else {
                        snapshot.address[register - 8]
                    };
                    if predecrement {
                        effective_address = effective_address.wrapping_sub(size);
                        self.registers.address[ea_reg] = effective_address;
                    }
                    if size == 2 {
                        bus.write16(effective_address, value as u16);
                    } else {
                        bus.write32(effective_address, value);
                    }
                    if !predecrement {
                        effective_address = effective_address.wrapping_add(size);
                    }
                    transfers = transfers.saturating_add(1);
                }
            }
            8u8.saturating_add(transfers.saturating_mul(if size == 4 { 8 } else { 4 }))
        } else if opcode & 0xFFF8 == 0x4E50 {
            // LINK An,#displacement
            let register = (opcode & 7) as usize;
            let displacement = self.fetch16(bus) as i16 as i32 as u32;
            self.push32(bus, self.registers.address[register]);
            self.registers.address[register] = self.registers.address[7];
            self.registers.address[7] = self.registers.address[7].wrapping_add(displacement);
            16
        } else if opcode & 0xFFF8 == 0x4E58 {
            // UNLK An
            let register = (opcode & 7) as usize;
            self.registers.address[7] = self.registers.address[register];
            let value = self.pop32(bus);
            self.registers.address[register] = value;
            12
        } else if opcode & 0xFFF0 == 0x4E60 || opcode & 0xFFF0 == 0x4E68 {
            // MOVE between an address register and the user stack pointer.
            if !self.supervisor() {
                return Err(CpuFault::IllegalInstruction { opcode, address });
            }
            let register = (opcode & 7) as usize;
            if opcode & 0xFFF8 == 0x4E60 {
                self.usp = self.registers.address[register];
            } else {
                self.registers.address[register] = self.usp;
            }
            4
        } else if opcode & 0xF1C0 == 0x41C0 {
            // LEA <control EA>,An
            let mode = ((opcode >> 3) & 7) as u8;
            let reg = (opcode & 7) as usize;
            let destination = ((opcode >> 9) & 7) as usize;
            let value = self.control_address(bus, mode, reg)
                .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
            self.registers.address[destination] = value;
            4
        } else if opcode & 0xFFC0 == 0x4840
            || opcode & 0xFFC0 == 0x4E80
            || opcode & 0xFFC0 == 0x4EC0
        {
            // PEA, JSR, JMP use control addressing modes only.
            let mode = ((opcode >> 3) & 7) as u8;
            let reg = (opcode & 7) as usize;
            let target = self.control_address(bus, mode, reg)
                .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
            match opcode & 0xFFC0 {
                0x4840 => {
                    self.push32(bus, target);
                    12
                }
                0x4E80 => {
                    self.push32(bus, self.registers.pc);
                    self.registers.pc = target;
                    16
                }
                0x4EC0 => {
                    self.registers.pc = target;
                    8
                }
                _ => unreachable!(),
            }
        } else if opcode & 0xFFC0 == 0x4AC0 {
            // TAS: test the original byte, then set its high bit.
            let mode = ((opcode >> 3) & 7) as u8;
            let register = (opcode & 7) as usize;
            let valid = mode == 0 || matches!(mode, 2..=6) || (mode == 7 && register <= 1);
            if !valid {
                return Err(CpuFault::IllegalInstruction { opcode, address });
            }
            let value = self.read_ea(bus, mode, register, 1)
                .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
            self.set_nz(value, 1);
            self.write_ea(bus, mode, register, 1, value | 0x80)
                .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
            if mode == 0 { 4 } else { 10 }
        } else if opcode & 0xFF00 == 0x4200
            || opcode & 0xFF00 == 0x4A00
            || opcode & 0xFF00 == 0x4400
            || opcode & 0xFF00 == 0x4600
        {
            // CLR, TST, NEG, NOT.
            let operation = (opcode >> 8) as u8;
            let size = match (opcode >> 6) & 3 {
                0 => 1, 1 => 2, 2 => 4,
                _ => return Err(CpuFault::IllegalInstruction { opcode, address }),
            };
            let mode = ((opcode >> 3) & 7) as u8;
            let reg = (opcode & 7) as usize;
            let valid = match mode {
                0 => true,
                2..=6 => true,
                7 => reg <= 1,
                _ => false,
            };
            if !valid {
                return Err(CpuFault::IllegalInstruction { opcode, address });
            }
            let old = self.read_ea(bus, mode, reg, size)
                .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
            let mask = Self::size_mask(size);
            let result = match operation {
                0x42 => 0,
                0x44 => 0u32.wrapping_sub(old) & mask,
                0x46 => !old & mask,
                0x4A => old,
                _ => unreachable!(),
            };
            if operation == 0x44 {
                self.arithmetic_flags(0, old, result, size, true, true);
            } else {
                self.set_nz(result, size);
            }
            if operation != 0x4A {
                self.write_ea(bus, mode, reg, size, result)
                    .map_err(|_| CpuFault::IllegalInstruction { opcode, address })?;
            }
            if mode == 0 { 4 } else { 8 }
        } else if opcode == 0x4E71 {
            4 // NOP
        } else if opcode & 0xF100 == 0x7000 {
            // MOVEQ #imm, Dn
            let register = ((opcode >> 9) & 7) as usize;
            let immediate = (opcode as u8 as i8 as i32) as u32;
            self.registers.data[register] = immediate;
            self.set_nz_long(immediate);
            4
        } else if opcode & 0xF000 == 0x6000 {
            // Bcc / BRA / BSR. A zero byte selects a signed extension word.
            let condition = ((opcode >> 8) & 0x0F) as u8;
            let displacement = if opcode as u8 == 0 {
                self.fetch16(bus) as i16 as i32
            } else {
                opcode as u8 as i8 as i32
            };
            let take = condition == 0 || condition == 1 || self.condition_true(condition);
            if take {
                if condition == 1 {
                    self.push32(bus, self.registers.pc);
                }
                self.registers.pc = self.registers.pc.wrapping_add(displacement as u32);
                if condition == 1 { 18 } else { 10 }
            } else {
                8
            }
        } else if opcode == 0x4E75 {
            // RTS
            self.registers.pc = self.pop32(bus);
            16
        } else {
            return Err(CpuFault::IllegalInstruction { opcode, address });
        };

        Ok(StepResult { opcode, cycles })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct TestBus {
        memory: Vec<u8>,
    }

    impl TestBus {
        fn new() -> Self {
            Self { memory: vec![0; 0x10000] }
        }

        fn put16(&mut self, address: usize, value: u16) {
            self.memory[address] = (value >> 8) as u8;
            self.memory[address + 1] = value as u8;
        }
    }

    impl Bus for TestBus {
        fn read8(&mut self, address: u32) -> u8 {
            self.memory[address as usize]
        }

        fn write8(&mut self, address: u32, value: u8) {
            self.memory[address as usize] = value;
        }
    }

    #[test]
    fn reset_loads_initial_stack_and_program_counter() {
        let mut cpu = M68000::default();
        cpu.reset(0x00FF_FF00, 0x0000_0200);
        assert_eq!(cpu.registers.address[7], 0x00FF_FF00);
        assert_eq!(cpu.registers.pc, 0x200);
        assert!(cpu.supervisor());
        assert!(!cpu.stopped);
    }

    #[test]
    fn executes_moveq_and_updates_condition_codes() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x70FF); // MOVEQ #-1, D0
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);

        let result = cpu.step(&mut bus).unwrap();
        assert_eq!(result.cycles, 4);
        assert_eq!(cpu.registers.data[0], u32::MAX);
        assert_eq!(cpu.registers.status & FLAG_N, 0);
        assert_ne!(cpu.registers.status & FLAG_Z, 0);
    }

    #[test]
    fn branch_equal_uses_extension_word() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x6700); // BEQ with word displacement
        bus.put16(0x202, 0x0006);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.status |= FLAG_Z;

        let result = cpu.step(&mut bus).unwrap();
        assert_eq!(result.cycles, 10);
        assert_eq!(cpu.registers.pc, 0x20A);
    }

    #[test]
    fn bsr_pushes_return_address_and_rts_restores_it() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x6104); // BSR +4
        bus.put16(0x206, 0x4E75); // RTS
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.pc, 0x206);
        assert_eq!(cpu.registers.address[7], 0x7FFC);
        assert_eq!(bus.read32(0x7FFC), 0x202);

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.pc, 0x202);
        assert_eq!(cpu.registers.address[7], 0x8000);
    }


    #[test]
    fn move_long_register_to_address_indirect_memory() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x2080); // MOVE.L D0,(A0)
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0x1234_ABCD;
        cpu.registers.address[0] = 0x3000;

        cpu.step(&mut bus).unwrap();
        assert_eq!(bus.read32(0x3000), 0x1234_ABCD);
        assert_eq!(cpu.registers.pc, 0x202);
    }

    #[test]
    fn move_word_immediate_to_data_register_preserves_upper_word() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x303C); // MOVE.W #$BEEF,D0
        bus.put16(0x202, 0xBEEF);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0x1234_5678;

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0x1234_BEEF);
        assert_eq!(cpu.registers.status & FLAG_N, 0);
    }

    #[test]
    fn movea_word_sign_extends_without_changing_condition_codes() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x3240); // MOVEA.W D0,A1
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0x0000_8001;
        cpu.registers.status |= FLAG_Z;

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.address[1], 0xFFFF_8001);
        assert_ne!(cpu.registers.status & FLAG_Z, 0);
    }


    #[test]
    fn move_word_uses_brief_indexed_addressing() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x3030); // MOVE.W (4,A0,D1.W),D0
        bus.put16(0x202, 0x1004); // D1.W + displacement 4
        bus.put16(0x3006, 0xCAFE);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.address[0] = 0x3000;
        cpu.registers.data[1] = 2;

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0] & 0xFFFF, 0xCAFE);
        assert_eq!(cpu.registers.pc, 0x204);
    }

    #[test]
    fn move_word_uses_pc_relative_displacement() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x303A); // MOVE.W (d16,PC),D0
        bus.put16(0x202, 0x0010);
        bus.put16(0x212, 0xBEEF);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0] & 0xFFFF, 0xBEEF);
        assert_eq!(cpu.registers.pc, 0x204);
    }


    #[test]
    fn add_and_subtract_data_registers_update_flags() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0xD280);
        bus.put16(0x202, 0x9280);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 1;
        cpu.registers.data[1] = 0x7FFF_FFFF;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[1], 0x8000_0000);
        assert_ne!(cpu.registers.status & FLAG_N, 0);
        assert_ne!(cpu.registers.status & FLAG_V, 0);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[1], 0x7FFF_FFFF);
    }

    #[test]
    fn cmp_preserves_destination_and_extend_flag() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0xB081);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 3;
        cpu.registers.data[1] = 5;
        cpu.registers.status |= FLAG_X;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 3);
        assert_ne!(cpu.registers.status & FLAG_N, 0);
        assert_ne!(cpu.registers.status & FLAG_C, 0);
        assert_ne!(cpu.registers.status & FLAG_X, 0);
    }

    #[test]
    fn and_or_data_register_operations() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0xC081);
        bus.put16(0x202, 0x8081);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0xF0;
        cpu.registers.data[1] = 0x0F;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0);
        assert_ne!(cpu.registers.status & FLAG_Z, 0);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0x0F);
    }


    #[test]
    fn immediate_add_and_subtract_update_data_register() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x0600); // ADDI.B #$01,D0
        bus.put16(0x202, 0x0001);
        bus.put16(0x204, 0x0400); // SUBI.B #$02,D0
        bus.put16(0x206, 0x0002);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0x1234_567F;

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0x1234_5680);
        assert_ne!(cpu.registers.status & FLAG_V, 0);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0x1234_567E);
    }

    #[test]
    fn immediate_compare_does_not_write_destination() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x0C40); // CMPI.W #$0005,D0
        bus.put16(0x202, 0x0005);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 5;

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 5);
        assert_ne!(cpu.registers.status & FLAG_Z, 0);
    }

    #[test]
    fn immediate_and_or_xor_work_on_data_register() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x0240); // ANDI.W #$00F0,D0
        bus.put16(0x202, 0x00F0);
        bus.put16(0x204, 0x0040); // ORI.B #$0F,D0
        bus.put16(0x206, 0x000F);
        bus.put16(0x208, 0x0A40); // EORI.W #$00FF,D0
        bus.put16(0x20A, 0x00FF);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0x1234_ABCD;

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0x1234_00C0);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0x1234_00CF);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0x1234_0030);
    }


    #[test]
    fn clr_clears_operand_and_sets_zero() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x4240); // CLR.W D0
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0x1234_ABCD;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0x1234_0000);
        assert_ne!(cpu.registers.status & FLAG_Z, 0);
    }

    #[test]
    fn neg_and_not_modify_register_operand() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x4440); // NEG.W D0
        bus.put16(0x202, 0x4640); // NOT.W D0
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 1;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0] & 0xFFFF, 0xFFFF);
        assert_ne!(cpu.registers.status & FLAG_N, 0);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0] & 0xFFFF, 0);
    }

    #[test]
    fn tst_updates_flags_without_writing_operand() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x4A80); // TST.L D0
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0x8000_0000;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0x8000_0000);
        assert_ne!(cpu.registers.status & FLAG_N, 0);
    }


    #[test]
    fn register_logical_shift_left_and_arithmetic_shift_right() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0xE348); // LSL.W #1,D0
        bus.put16(0x202, 0xE240); // ASR.W #1,D0
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0x0000_4001;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0] & 0xFFFF, 0x8002);
        assert_ne!(cpu.registers.status & FLAG_C, 0);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0] & 0xFFFF, 0xC001);
    }

    #[test]
    fn rotate_through_extend_uses_and_updates_extend_flag() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0xE350); // ROXL.W #1,D0
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0x8000;
        cpu.registers.status |= FLAG_X;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0] & 0xFFFF, 1);
        assert_ne!(cpu.registers.status & FLAG_X, 0);
        assert_ne!(cpu.registers.status & FLAG_C, 0);
    }

    #[test]
    fn memory_shift_operates_on_word_effective_address() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0xE7D0); // LSL.W (A0)
        bus.put16(0x3000, 0x4001);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.address[0] = 0x3000;
        cpu.step(&mut bus).unwrap();
        assert_eq!(bus.read16(0x3000), 0x8002);
    }

    #[test]
    fn lea_loads_control_effective_address() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x41E8); // LEA 8(A0),A0
        bus.put16(0x202, 8);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.address[0] = 0x3000;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.address[0], 0x3008);
    }

    #[test]
    fn pea_pushes_effective_address() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x4850); // PEA (A0)
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.address[0] = 0x1234_5678;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.address[7], 0x7FFC);
        assert_eq!(bus.read32(0x7FFC), 0x1234_5678);
    }

    #[test]
    fn jsr_pushes_return_address_and_jumps_then_rts_returns() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x4E90); // JSR (A0)
        bus.put16(0x3000, 0x4E75); // RTS
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.address[0] = 0x3000;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.pc, 0x3000);
        assert_eq!(bus.read32(0x7FFC), 0x202);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.pc, 0x202);
    }

    #[test]
    fn jmp_changes_program_counter_without_stack_write() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x4ED0); // JMP (A0)
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.address[0] = 0x4560;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.pc, 0x4560);
        assert_eq!(cpu.registers.address[7], 0x8000);
    }



    #[test]
    fn movem_registers_to_memory_and_back() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x48E0); // MOVEM.L D0-D1/A0,-(A0)
        bus.put16(0x202, 0xC080);
        bus.put16(0x204, 0x4CD8); // MOVEM.L (A0)+,D0-D1/A0
        bus.put16(0x206, 0xC080);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0x1111_2222;
        cpu.registers.data[1] = 0x3333_4444;
        cpu.registers.address[0] = 0x5000;

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.address[0], 0x4FF4);
        assert_eq!(bus.read32(0x4FF4), 0x1111_2222);
        assert_eq!(bus.read32(0x4FF8), 0x3333_4444);
        assert_eq!(bus.read32(0x4FFC), 0x5000);

        cpu.registers.data[0] = 0;
        cpu.registers.data[1] = 0;
        cpu.registers.address[0] = 0x4FF4;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0x1111_2222);
        assert_eq!(cpu.registers.data[1], 0x3333_4444);
        assert_eq!(cpu.registers.address[0], 0x5000);
    }

    #[test]
    fn movem_word_load_sign_extends_register_values() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x4C90); // MOVEM.W (A0),D0-D1
        bus.put16(0x202, 0x0003);
        bus.put16(0x3000, 0x8001);
        bus.put16(0x3002, 0x7FFF);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.address[0] = 0x3000;

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0xFFFF_8001);
        assert_eq!(cpu.registers.data[1], 0x0000_7FFF);
    }


    #[test]
    fn scc_writes_condition_result_without_changing_flags() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x56C0); // SNE D0
        bus.put16(0x202, 0x57D0); // SEQ (A0)
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0x1234_5678;
        cpu.registers.address[0] = 0x3000;
        cpu.registers.status |= FLAG_Z;
        let old_flags = cpu.registers.status;

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0x1234_5600);
        assert_eq!(cpu.registers.status, old_flags);
        cpu.step(&mut bus).unwrap();
        assert_eq!(bus.read8(0x3000), 0xFF);
        assert_eq!(cpu.registers.status, old_flags);
    }

    #[test]
    fn dbcc_decrements_and_branches_until_counter_expires() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x56C8); // DBNE D0,+4
        bus.put16(0x202, 0x0004);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0xABCD_0001;
        cpu.registers.status |= FLAG_Z;

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0xABCD_0000);
        assert_eq!(cpu.registers.pc, 0x208);

        cpu.registers.pc = 0x200;
        cpu.registers.status |= FLAG_Z;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0xABCD_0000);
        assert_eq!(cpu.registers.pc, 0x204);
    }


    #[test]
    fn swap_and_extend_update_registers_and_flags() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x4840); // SWAP D0
        bus.put16(0x202, 0x4881); // EXT.W D1
        bus.put16(0x204, 0x48C2); // EXT.L D2
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0x1234_ABCD;
        cpu.registers.data[1] = 0xAAAA_0080;
        cpu.registers.data[2] = 0x0000_8001;

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0xABCD_1234);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[1], 0xAAAA_FF80);
        assert_ne!(cpu.registers.status & FLAG_N, 0);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[2], 0xFFFF_8001);
    }

    #[test]
    fn tas_sets_high_bit_and_tests_original_value() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x4AD0); // TAS (A0)
        bus.write8(0x3000, 0x01);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.address[0] = 0x3000;
        cpu.registers.status |= FLAG_X;

        cpu.step(&mut bus).unwrap();
        assert_eq!(bus.read8(0x3000), 0x81);
        assert_eq!(cpu.registers.status & (FLAG_N | FLAG_Z), 0);
        assert_ne!(cpu.registers.status & FLAG_X, 0);
    }

    #[test]
    fn nbcd_performs_decimal_negation_and_sticky_zero() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x4800); // NBCD D0
        bus.put16(0x202, 0x4801); // NBCD D1
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0x12;
        cpu.registers.data[1] = 0;
        cpu.registers.status |= FLAG_Z;

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0] & 0xFF, 0x88);
        assert_ne!(cpu.registers.status & (FLAG_C | FLAG_X), 0);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[1] & 0xFF, 0);
        assert_eq!(cpu.registers.status & FLAG_Z, 0);
    }

    #[test]
    fn link_and_unlink_manage_a_stack_frame() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x4E50); // LINK A0,#-8
        bus.put16(0x202, 0xFFF8);
        bus.put16(0x204, 0x4E58); // UNLK A0
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.address[0] = 0x1234;

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.address[0], 0x7FFC);
        assert_eq!(cpu.registers.address[7], 0x7FF4);
        assert_eq!(bus.read32(0x7FFC), 0x1234);

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.address[0], 0x1234);
        assert_eq!(cpu.registers.address[7], 0x8000);
    }

    #[test]
    fn move_usp_transfers_values_in_supervisor_mode() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x4E60); // MOVE A0,USP
        bus.put16(0x202, 0x4E68); // MOVE USP,A0
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.address[0] = 0x1234_5678;

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.usp, 0x1234_5678);
        cpu.registers.address[0] = 0;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.address[0], 0x1234_5678);
    }

    #[test]
    fn move_usp_is_privileged() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x4E60);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.status &= !0x2000;
        assert!(matches!(cpu.step(&mut bus), Err(CpuFault::IllegalInstruction { .. })));
    }

    #[test]
    fn exg_swaps_data_address_and_address_registers() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0xC141); // EXG D0,D1
        bus.put16(0x202, 0xC34B); // EXG A1,A3
        bus.put16(0x204, 0xC188); // EXG D0,A0
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0x1111;
        cpu.registers.data[1] = 0x2222;
        cpu.registers.address[1] = 0xAAAA;
        cpu.registers.address[3] = 0xBBBB;
        cpu.registers.address[0] = 0x3333;

        cpu.step(&mut bus).unwrap();
        cpu.step(&mut bus).unwrap();
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0x3333);
        assert_eq!(cpu.registers.data[1], 0x1111);
        assert_eq!(cpu.registers.address[0], 0x2222);
        assert_eq!(cpu.registers.address[1], 0xBBBB);
        assert_eq!(cpu.registers.address[3], 0xAAAA);
    }

    #[test]
    fn multiply_unsigned_and_signed_word_operands() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0xC2C1); // MULU.W D1,D1
        bus.put16(0x202, 0xC5C2); // MULS.W D2,D2
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[1] = 7;
        cpu.registers.data[2] = 0xFFFF_FFFE;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[1], 49);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[2], 4);
    }

    #[test]
    fn divide_unsigned_and_signed_pack_remainder_and_quotient() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x80C1); // DIVU.W D1,D0
        bus.put16(0x202, 0x81C2); // DIVS.W D2,D0
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 100;
        cpu.registers.data[1] = 9;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0x0001_000B);
        cpu.registers.data[0] = (-100i32) as u32;
        cpu.registers.data[2] = 9;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0], 0xFFFF_FFF5);
    }

    #[test]
    fn divide_by_zero_reports_a_distinct_cpu_fault() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x80C1);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        assert_eq!(cpu.step(&mut bus), Err(CpuFault::DivisionByZero { opcode: 0x80C1, address: 0x200 }));
    }

    #[test]
    fn adda_suba_and_cmpa_use_full_address_register_width() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0xD3C0); // ADDA.W D0,A1
        bus.put16(0x202, 0x93C1); // SUBA.W D1,A1
        bus.put16(0x204, 0xB3C2); // CMPA.W D2,A1
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0x0000_7FFF;
        cpu.registers.data[1] = 0x0000_0002;
        cpu.registers.data[2] = 0x0000_8000;
        cpu.registers.address[1] = 0x0001_0000;

        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.address[1], 0x0001_7FFF);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.address[1], 0x0001_7FFD);
        let before = cpu.registers.address[1];
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.address[1], before);
        assert_eq!(cpu.registers.status & FLAG_N, 0);
    }

    #[test]
    fn adda_long_and_cmpa_preserve_extend_flag() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0xD5C0); // ADDA.L D0,A2
        bus.put16(0x202, 0xB5C1); // CMPA.L D1,A2
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.address[2] = 0xFFFF_FFF0;
        cpu.registers.data[0] = 0x30;
        cpu.registers.data[1] = 0x20;
        cpu.registers.status |= FLAG_X;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.address[2], 0x20);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.address[2], 0x20);
        assert_ne!(cpu.registers.status & FLAG_X, 0);
        assert_ne!(cpu.registers.status & FLAG_Z, 0);
    }

    #[test]
    fn addx_and_subx_include_extend() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0xD101);
        bus.put16(0x202, 0x9101);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 0x0F;
        cpu.registers.data[1] = 0;
        cpu.registers.status |= FLAG_X;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0] & 0xFF, 0x10);
        cpu.registers.data[0] = 0x10;
        cpu.registers.data[1] = 0;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0] & 0xFF, 0x0F);
    }

    #[test]
    fn addx_subx_and_bcd_memory_modes_predecrement() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0xD109);
        bus.put16(0x202, 0x9109);
        bus.put16(0x204, 0xC109);
        bus.put16(0x206, 0x8109);
        bus.write8(0x2FFF, 1);
        bus.write8(0x3FFF, 2);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.address[0] = 0x4000;
        cpu.registers.address[1] = 0x3000;
        cpu.step(&mut bus).unwrap();
        assert_eq!(bus.read8(0x3FFF), 3);
        cpu.registers.address[0] = 0x4000;
        cpu.registers.address[1] = 0x3000;
        cpu.step(&mut bus).unwrap();
        assert_eq!(bus.read8(0x3FFF), 2);
        bus.write8(0x2FFF, 1);
        bus.write8(0x3FFF, 9);
        cpu.registers.address[0] = 0x4000;
        cpu.registers.address[1] = 0x3000;
        cpu.step(&mut bus).unwrap();
        assert_eq!(bus.read8(0x3FFF), 0x10);
        bus.write8(0x2FFF, 1);
        bus.write8(0x3FFF, 0x10);
        cpu.registers.address[0] = 0x4000;
        cpu.registers.address[1] = 0x3000;
        cpu.step(&mut bus).unwrap();
        assert_eq!(bus.read8(0x3FFF), 9);
    }

    #[test]
    fn abcd_and_sbcd_adjust_decimal_register_operands() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0xC101);
        bus.put16(0x202, 0x8101);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.data[0] = 9;
        cpu.registers.data[1] = 1;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0] & 0xFF, 0x10);
        cpu.registers.data[0] = 0x10;
        cpu.registers.data[1] = 1;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0] & 0xFF, 9);
    }

    #[test]
    fn cmpm_compares_postincrement_memory_operands_and_preserves_extend() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0xB149); // CMPM.B (A1)+,(A0)+
        bus.put16(0x202, 0xB349); // CMPM.W (A1)+,(A1)+
        bus.write8(0x3000, 0x20);
        bus.write8(0x4000, 0x10);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.address[0] = 0x4000;
        cpu.registers.address[1] = 0x3000;
        cpu.registers.status |= FLAG_X;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.address[0], 0x4001);
        assert_eq!(cpu.registers.address[1], 0x3001);
        assert_ne!(cpu.registers.status & FLAG_C, 0);
        assert_ne!(cpu.registers.status & FLAG_X, 0);
        bus.write16(0x3002, 0x1234);
        bus.write16(0x3004, 0x1234);
        cpu.registers.address[1] = 0x3002;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.address[1], 0x3006);
        assert_ne!(cpu.registers.status & FLAG_Z, 0);
    }

    #[test]
    #[test]
    #[test]
    fn rte_restores_status_and_program_counter() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x4E73); // RTE
        bus.put16(0x8000, 0x0015);
        bus.put32(0x8002, 0x0000_1234);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.status, 0x0015);
        assert_eq!(cpu.registers.pc, 0x1234);
        assert_eq!(cpu.registers.address[7], 0x8006);
    }

    #[test]
    fn rte_is_privileged() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x4E73);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.status &= !0x2000;
        assert!(matches!(cpu.step(&mut bus), Err(CpuFault::IllegalInstruction { opcode: 0x4E73, .. })));
    }

    fn move_status_register_in_both_directions() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x46FC); // MOVE.W #$2700,SR
        bus.put16(0x202, 0x2700);
        bus.put16(0x204, 0x40C0); // MOVE.W SR,D0
        bus.put16(0x206, 0x44C1); // MOVE.W D1,CCR
        bus.put16(0x208, 0x46C2); // MOVE.W D2,SR
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.status, 0x2700);
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.data[0] & 0xFFFF, 0x2700);
        cpu.registers.data[1] = 0x15;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.status, 0x2715);
        cpu.registers.data[2] = 0x2000;
        cpu.step(&mut bus).unwrap();
        assert_eq!(cpu.registers.status, 0x2000);
    }

    #[test]
    fn move_to_status_register_requires_supervisor_mode() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0x46C0); // MOVE.W D0,SR
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        cpu.registers.status &= !0x2000;
        assert!(matches!(
            cpu.step(&mut bus),
            Err(CpuFault::IllegalInstruction { opcode: 0x46C0, address: 0x200 })
        ));
    }

    fn unknown_opcode_reports_its_address() {
        let mut bus = TestBus::new();
        bus.put16(0x200, 0xFFFF);
        let mut cpu = M68000::default();
        cpu.reset(0x8000, 0x200);
        assert_eq!(
            cpu.step(&mut bus),
            Err(CpuFault::IllegalInstruction { opcode: 0xFFFF, address: 0x200 })
        );
    }
}
