//! DWARF location evaluation and access to memory/register/value pieces.
use super::Debugger;
use crate::{
    dwarf_info::{CfaDescription, ExpressionContext, LocationDescription},
    registers,
};
use anyhow::{anyhow, bail, Result};
use gimli::{EvaluationResult, Reader};
use rust_i18n::t;

#[derive(Clone, Debug)]
enum PieceLocation {
    Memory(u64),
    Register(u16),
    Value(Vec<u8>),
    Unavailable,
}

#[derive(Clone, Debug)]
struct Piece {
    location: PieceLocation,
    bits: Option<u64>,
    offset: u64,
}

#[derive(Clone, Debug)]
pub(super) struct VariableLocation {
    pieces: Vec<Piece>,
    offset: u64,
}

impl From<u64> for VariableLocation {
    fn from(address: u64) -> Self {
        Self {
            pieces: vec![Piece {
                location: PieceLocation::Memory(address),
                bits: None,
                offset: 0,
            }],
            offset: 0,
        }
    }
}
impl From<&VariableLocation> for VariableLocation {
    fn from(location: &VariableLocation) -> Self {
        location.clone()
    }
}

impl VariableLocation {
    pub fn offset(&self, bytes: u64) -> Result<Self> {
        let mut location = self.clone();
        location.offset = location
            .offset
            .checked_add(
                bytes
                    .checked_mul(8)
                    .ok_or_else(|| anyhow!("{}", t!("dbg.location_bounds")))?,
            )
            .ok_or_else(|| anyhow!("{}", t!("dbg.location_bounds")))?;
        Ok(location)
    }

    pub fn address(&self) -> Result<u64> {
        if let [Piece {
            location: PieceLocation::Memory(address),
            offset,
            bits: None,
        }] = self.pieces.as_slice()
        {
            let offset = offset
                .checked_add(self.offset)
                .ok_or_else(|| anyhow!("{}", t!("dbg.location_bounds")))?;
            if offset % 8 == 0 {
                return address
                    .checked_add(offset / 8)
                    .ok_or_else(|| anyhow!("{}", t!("dbg.location_bounds")));
            }
        }
        bail!("{}", t!("dbg.location_no_address"))
    }
}

fn value_bytes(value: gimli::Value) -> Vec<u8> {
    use gimli::Value::*;
    match value {
        Generic(v) | U64(v) => v.to_le_bytes().to_vec(),
        I64(v) => v.to_le_bytes().to_vec(),
        U32(v) => v.to_le_bytes().to_vec(),
        I32(v) => v.to_le_bytes().to_vec(),
        U16(v) => v.to_le_bytes().to_vec(),
        I16(v) => v.to_le_bytes().to_vec(),
        U8(v) => vec![v],
        I8(v) => vec![v as u8],
        F32(v) => v.to_le_bytes().to_vec(),
        F64(v) => v.to_le_bytes().to_vec(),
    }
}

impl Debugger {
    fn register_bytes(&self, register: u16, regs: &registers::Regs) -> Result<Vec<u8>> {
        if register <= 16 {
            return Ok(self.dwarf_reg_value(register, regs)?.to_le_bytes().to_vec());
        }
        if (17..=32).contains(&register) {
            let fp = registers::get_fpregs(self.pid()?)?;
            return Ok(
                fp.xmm_space[(register as usize - 17) * 4..(register as usize - 16) * 4]
                    .iter()
                    .flat_map(|word| word.to_le_bytes())
                    .collect(),
            );
        }
        bail!("{}", t!("dbg.unsupported_dwarf_reg", other = register))
    }

    fn write_register_bytes(&self, register: u16, bytes: &[u8]) -> Result<()> {
        if register <= 16 {
            let mut regs = registers::get_regs(self.pid()?)?;
            let name = dwarf_register_name(register)?;
            let value = u64::from_le_bytes(bytes.try_into()?);
            if !registers::set_by_name(&mut regs, name, value) {
                bail!("{}", t!("dbg.reg_get_failed", name = name));
            }
            return registers::set_regs(self.pid()?, &regs);
        }
        if (17..=32).contains(&register) {
            let mut fp = registers::get_fpregs(self.pid()?)?;
            for (word, bytes) in fp.xmm_space
                [(register as usize - 17) * 4..(register as usize - 16) * 4]
                .iter_mut()
                .zip(bytes.chunks_exact(4))
            {
                *word = u32::from_le_bytes(bytes.try_into()?);
            }
            return registers::set_fpregs(self.pid()?, &fp);
        }
        bail!("{}", t!("dbg.unsupported_dwarf_reg", other = register))
    }

    pub(super) fn dwarf_reg_value(&self, register: u16, regs: &registers::Regs) -> Result<u64> {
        let name = dwarf_register_name(register)?;
        registers::get_by_name(regs, name)
            .ok_or_else(|| anyhow!("{}", t!("dbg.reg_get_failed", name = name)))
    }

    pub(super) fn call_frame_cfa(
        &self,
        regs: &registers::Regs,
        context: ExpressionContext,
    ) -> Result<u64> {
        match self.dwarf.cfa(regs.rip.wrapping_sub(self.load_bias))? {
            Some(CfaDescription::Register(register, offset)) => Ok(self
                .dwarf_reg_value(register.0, regs)?
                .wrapping_add_signed(offset)),
            Some(CfaDescription::Expression(bytes)) => self
                .evaluate_location(&bytes, context, None, regs, false)?
                .scalar(self, regs),
            // Preserve support for binaries without any CFI.
            None => Ok(regs.rbp.wrapping_add(16)),
        }
    }

    pub(super) fn eval_frame_base(
        &self,
        description: &LocationDescription,
        regs: &registers::Regs,
    ) -> Result<u64> {
        let expression = description
            .expression_at(regs.rip.wrapping_sub(self.load_bias))
            .ok_or_else(|| anyhow!("{}", t!("dbg.no_frame_base")))?;
        self.evaluate_location(expression, description.context, None, regs, true)?
            .scalar(self, regs)
    }

    pub(super) fn eval_location(
        &self,
        description: &LocationDescription,
        frame: Option<&LocationDescription>,
        regs: &registers::Regs,
    ) -> Result<VariableLocation> {
        let expression = description
            .expression_at(regs.rip.wrapping_sub(self.load_bias))
            .filter(|expr| !expr.is_empty())
            .ok_or_else(|| anyhow!("{}", t!("dbg.location_unavailable")))?;
        self.evaluate_location(expression, description.context, frame, regs, true)
    }

    fn evaluate_location(
        &self,
        bytes: &[u8],
        context: ExpressionContext,
        frame: Option<&LocationDescription>,
        regs: &registers::Regs,
        allow_cfa: bool,
    ) -> Result<VariableLocation> {
        let rewritten = rewrite_float_conversions(bytes, context.encoding, |offset| {
            matches!(
                self.dwarf.base_type(context, offset),
                Ok(gimli::ValueType::F32 | gimli::ValueType::F64)
            )
        });
        let bytes = rewritten.as_deref().unwrap_or(bytes);
        let expression = gimli::Expression(gimli::EndianSlice::new(bytes, gimli::LittleEndian));
        let mut evaluation = expression.evaluation(context.encoding);
        evaluation.set_max_iterations(4096);
        let mut state = evaluation.evaluate().map_err(location_error)?;
        loop {
            state = match state {
                EvaluationResult::Complete => break,
                EvaluationResult::RequiresMemory {
                    address,
                    size,
                    space: None,
                    base_type,
                } => {
                    let bytes = self.read_mem(address, size as usize)?;
                    let ty = self.dwarf.base_type(context, base_type)?;
                    let value = if ty == gimli::ValueType::Generic {
                        let mut buf = [0; 8];
                        buf[..bytes.len()].copy_from_slice(&bytes);
                        gimli::Value::Generic(u64::from_le_bytes(buf))
                    } else {
                        gimli::Value::parse(
                            ty,
                            gimli::EndianSlice::new(&bytes, gimli::LittleEndian),
                        )
                        .map_err(location_error)?
                    };
                    evaluation.resume_with_memory(value)
                }
                EvaluationResult::RequiresRegister {
                    register,
                    base_type,
                } => {
                    let bytes = self.register_bytes(register.0, regs)?;
                    let ty = self.dwarf.base_type(context, base_type)?;
                    let value = if ty == gimli::ValueType::Generic {
                        gimli::Value::Generic(u64::from_le_bytes(bytes[..8].try_into()?))
                    } else {
                        gimli::Value::parse(
                            ty,
                            gimli::EndianSlice::new(&bytes, gimli::LittleEndian),
                        )
                        .map_err(location_error)?
                    };
                    evaluation.resume_with_register(value)
                }
                EvaluationResult::RequiresFrameBase => {
                    let frame = frame.ok_or_else(|| anyhow!("{}", t!("dbg.no_frame_base")))?;
                    evaluation.resume_with_frame_base(self.eval_frame_base(frame, regs)?)
                }
                EvaluationResult::RequiresCallFrameCfa if allow_cfa => {
                    evaluation.resume_with_call_frame_cfa(self.call_frame_cfa(regs, context)?)
                }
                EvaluationResult::RequiresRelocatedAddress(address) => {
                    evaluation.resume_with_relocated_address(self.runtime_addr(address))
                }
                EvaluationResult::RequiresIndexedAddress { index, relocate } => {
                    let address = self.dwarf.indexed_address(context, index)?;
                    evaluation.resume_with_indexed_address(if relocate {
                        self.runtime_addr(address)
                    } else {
                        address
                    })
                }
                EvaluationResult::RequiresBaseType(offset) => {
                    evaluation.resume_with_base_type(self.dwarf.base_type(context, offset)?)
                }
                // Entry-time values require a historical register snapshot. Never
                // substitute current registers and silently return a wrong value.
                other => bail!(
                    "{}",
                    t!("dbg.location_unsupported", detail = format!("{other:?}"))
                ),
            }
            .map_err(location_error)?;
        }
        let mut pieces = Vec::new();
        for piece in evaluation.result() {
            let location = match piece.location {
                gimli::Location::Address { address } => PieceLocation::Memory(address),
                gimli::Location::Register { register } => PieceLocation::Register(register.0),
                gimli::Location::Value { value } => PieceLocation::Value(value_bytes(value)),
                gimli::Location::Bytes { value } => {
                    PieceLocation::Value(value.to_slice()?.into_owned())
                }
                gimli::Location::Empty => PieceLocation::Unavailable,
                other => bail!(
                    "{}",
                    t!("dbg.location_unsupported", detail = format!("{other:?}"))
                ),
            };
            pieces.push(Piece {
                location,
                bits: piece.size_in_bits,
                offset: piece.bit_offset.unwrap_or(0),
            });
        }
        Ok(VariableLocation { pieces, offset: 0 })
    }

    pub(super) fn read_location(
        &self,
        location: &VariableLocation,
        size: usize,
    ) -> Result<Vec<u8>> {
        self.access_location(location, size, None)
    }

    pub(super) fn write_location(&self, location: &VariableLocation, bytes: &[u8]) -> Result<()> {
        self.access_location(location, bytes.len(), Some(bytes))
            .map(|_| ())
    }

    fn access_location(
        &self,
        location: &VariableLocation,
        size: usize,
        write: Option<&[u8]>,
    ) -> Result<Vec<u8>> {
        let bits = (size as u64)
            .checked_mul(8)
            .filter(|_| size <= 16 * 1024 * 1024)
            .ok_or_else(|| anyhow!("{}", t!("dbg.location_bounds")))?;
        let end = location
            .offset
            .checked_add(bits)
            .ok_or_else(|| anyhow!("{}", t!("dbg.location_bounds")))?;
        let regs = registers::get_regs(self.pid()?)?;
        let mut result = vec![0; size];
        let mut cursor = 0u64;
        let mut covered = 0;
        let mut updates = Vec::new();
        for piece in &location.pieces {
            let piece_end = cursor
                .checked_add(piece.bits.unwrap_or(end))
                .ok_or_else(|| anyhow!("{}", t!("dbg.location_bounds")))?;
            let begin = cursor.max(location.offset);
            let stop = piece_end.min(end);
            if begin < stop {
                let first = piece
                    .offset
                    .checked_add(begin - cursor)
                    .ok_or_else(|| anyhow!("{}", t!("dbg.location_bounds")))?;
                let last = first
                    .checked_add(stop - begin)
                    .ok_or_else(|| anyhow!("{}", t!("dbg.location_bounds")))?;
                let byte_start = first / 8;
                let byte_end = last.div_ceil(8);
                let mut data = match &piece.location {
                    PieceLocation::Memory(address) => self.read_mem(
                        address
                            .checked_add(byte_start)
                            .ok_or_else(|| anyhow!("{}", t!("dbg.location_bounds")))?,
                        (byte_end - byte_start) as usize,
                    )?,
                    PieceLocation::Register(register) => self.register_bytes(*register, &regs)?,
                    PieceLocation::Value(bytes) if write.is_none() => bytes.clone(),
                    PieceLocation::Value(_) => bail!("{}", t!("dbg.location_read_only")),
                    PieceLocation::Unavailable => bail!("{}", t!("dbg.location_unavailable")),
                };
                let source_base = if matches!(piece.location, PieceLocation::Memory(_)) {
                    byte_start * 8
                } else {
                    0
                };
                if last - source_base > data.len() as u64 * 8 {
                    bail!("{}", t!("dbg.location_unavailable"));
                }
                for i in 0..stop - begin {
                    let source = first + i - source_base;
                    let dest = begin + i - location.offset;
                    if let Some(bytes) = write {
                        let bit = (bytes[(dest / 8) as usize] >> (dest % 8)) & 1;
                        data[(source / 8) as usize] = (data[(source / 8) as usize]
                            & !(1 << (source % 8)))
                            | (bit << (source % 8));
                    } else {
                        let bit = (data[(source / 8) as usize] >> (source % 8)) & 1;
                        result[(dest / 8) as usize] |= bit << (dest % 8);
                    }
                }
                covered += stop - begin;
                if write.is_some() {
                    updates.push((piece.location.clone(), byte_start, data, first, last));
                }
            }
            cursor = piece_end;
            if cursor >= end {
                break;
            }
        }
        if covered != bits {
            bail!("{}", t!("dbg.location_unavailable"));
        }
        for (location, byte_start, data, first, last) in updates {
            match location {
                PieceLocation::Memory(address) => {
                    let mut current = self.read_mem(address + byte_start, data.len())?;
                    for bit in first..last {
                        let bit = bit - byte_start * 8;
                        current[(bit / 8) as usize] = (current[(bit / 8) as usize]
                            & !(1 << (bit % 8)))
                            | (data[(bit / 8) as usize] & (1 << (bit % 8)));
                    }
                    self.write_mem(address + byte_start, &current)?;
                }
                PieceLocation::Register(register) => {
                    // Re-read before writing to preserve updates from other pieces
                    // in the same physical register.
                    let mut current =
                        self.register_bytes(register, &registers::get_regs(self.pid()?)?)?;
                    for bit in first..last {
                        current[(bit / 8) as usize] = (current[(bit / 8) as usize]
                            & !(1 << (bit % 8)))
                            | (data[(bit / 8) as usize] & (1 << (bit % 8)));
                    }
                    self.write_register_bytes(register, &current)?;
                }
                _ => unreachable!(),
            }
        }
        Ok(result)
    }
}

impl VariableLocation {
    fn scalar(&self, dbg: &Debugger, regs: &registers::Regs) -> Result<u64> {
        match self.pieces.as_slice() {
            [Piece {
                location: PieceLocation::Memory(address),
                ..
            }] => Ok(*address),
            [Piece {
                location: PieceLocation::Register(register),
                ..
            }] => {
                let bytes = dbg.register_bytes(*register, regs)?;
                Ok(u64::from_le_bytes(bytes[..8].try_into()?))
            }
            [Piece {
                location: PieceLocation::Value(bytes),
                ..
            }] if bytes.len() <= 8 => {
                let mut buf = [0; 8];
                buf[..bytes.len()].copy_from_slice(bytes);
                Ok(u64::from_le_bytes(buf))
            }
            _ => bail!("{}", t!("dbg.location_unavailable")),
        }
    }
}

/// 浮動小数点数型への `DW_OP_convert` を、負の整数の符号を保つ命令列に
/// 置き換える。置き換えるものが無い場合や、解析できない式の場合は `None`
/// (元の式をそのまま評価し、不正な式のエラーもそこで報告する)。
///
/// gimli は整数を `u64` 経由で変換するため、-3 が 2^64-3 になってしまう。
/// 評価中のスタックの型は取得できないので、命令列の中で場合分けする。
/// 型を持たない値 (generic) は、DWARF の比較演算と同じく符号付きとみなす。
fn rewrite_float_conversions(
    bytes: &[u8],
    encoding: gimli::Encoding,
    is_float: impl Fn(gimli::UnitOffset<usize>) -> bool,
) -> Option<Vec<u8>> {
    use gimli::Operation;
    const DUP: u8 = 0x12;
    const MINUS: u8 = 0x1c;
    const NEG: u8 = 0x1f;
    const BRA: u8 = 0x28;
    const LT: u8 = 0x2d;
    const SKIP: u8 = 0x2f;
    const CONVERT: u8 = 0xa8;

    let mut reader = gimli::EndianSlice::new(bytes, gimli::LittleEndian);
    let mut output = Vec::new();
    let mut found = false;
    // 元の命令の位置 -> 置き換え後の位置 (分岐先の補正に使う)。
    let mut positions = std::collections::HashMap::new();
    let mut branches = Vec::new();
    while !reader.is_empty() {
        let start = bytes.len() - reader.len();
        let operation = Operation::parse(&mut reader, encoding).ok()?;
        let end = bytes.len() - reader.len();
        let raw = &bytes[start..end];
        positions.insert(start, output.len());
        match operation {
            Operation::Convert { base_type } if is_float(base_type) => {
                found = true;
                let len = i16::try_from(raw.len()).ok()?;
                let branch = |code: &mut Vec<u8>, opcode, distance: i16| {
                    code.push(opcode);
                    code.extend(distance.to_le_bytes());
                };
                // x < 0 (x - x は x と同じ型の 0) なら negative へ。
                output.extend([DUP, DUP, DUP, MINUS, LT]);
                branch(&mut output, BRA, len + 3);
                // direct: 0以上の値と浮動小数点数は、そのまま変換できる。
                output.extend(raw);
                branch(&mut output, SKIP, 13 + len);
                // negative: generic に変換すると、負の整数は0以外、負の
                // 浮動小数点数は0になる。後者は direct へ戻る。
                output.extend([DUP, CONVERT, 0]);
                branch(&mut output, BRA, 3);
                branch(&mut output, SKIP, -(len + 12));
                // 負の整数: 64ビットの絶対値を変換してから符号を戻す。
                output.extend([CONVERT, 0, NEG]);
                output.extend(raw);
                output.push(NEG);
            }
            Operation::Skip { target } | Operation::Bra { target } => {
                let target = end.checked_add_signed(target.into())?;
                output.extend(raw);
                branches.push((output.len(), target));
            }
            _ => output.extend(raw),
        }
    }
    if !found {
        return None;
    }
    positions.insert(bytes.len(), output.len());
    for (end, target) in branches {
        let distance = *positions.get(&target)? as i64 - end as i64;
        output[end - 2..end].copy_from_slice(&i16::try_from(distance).ok()?.to_le_bytes());
    }
    Some(output)
}

fn location_error(err: gimli::Error) -> anyhow::Error {
    anyhow::Error::new(err).context(t!("dbg.var_expr_parse_failed").to_string())
}

fn dwarf_register_name(register: u16) -> Result<&'static str> {
    [
        "rax", "rdx", "rcx", "rbx", "rsi", "rdi", "rbp", "rsp", "r8", "r9", "r10", "r11", "r12",
        "r13", "r14", "r15", "rip",
    ]
    .get(register as usize)
    .copied()
    .ok_or_else(|| anyhow!("{}", t!("dbg.unsupported_dwarf_reg", other = register)))
}
