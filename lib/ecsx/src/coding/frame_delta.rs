use super::{
    CodingId,
    buffer::{BufferError, Cursor, Emitter},
};
use crate::media::CodingRecord;

mod kernel;
pub use kernel::{FrameDeltaKernel, ScalarFrameDelta};

/// 残差控制字节中的重复块标志位。
const REPEAT: u8 = 0x40;
/// 残差控制字节中的字面量块标志位。
const LITERAL: u8 = 0x80;
/// 残差控制字节中的周期模式块标志位。
const PATTERN: u8 = 0xc0;
/// 单个重复块允许的最大重复长度。
const MAX_REPEAT: usize = 64;
/// 单个字面量块允许的最大字节数。
const MAX_LITERAL: usize = 64;
/// 单个模式块允许的最大周期。
const MAX_PATTERN: usize = 16;
/// 单个模式块允许的最大重复次数，等于 `u16::MAX + 2`。
const MAX_PATTERN_REPETITIONS: usize = u16::MAX as usize + 2;

/// 由上一帧同一单元的像素预测得到的无损字节残差。
///
/// 减法与重建使用模 256 运算。游程与短的重复残差模式可压缩未变化字节、
/// 恒定通道变化以及交错的像素通道。几何、参考标识、完整性与帧边界保留在
/// 周围的媒体记录中。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FrameDelta;

impl FrameDelta {
    /// 创建默认的帧差分编解码器。
    ///
    /// # 返回值
    /// 返回 `FrameDelta` 的无状态实例。
    pub const fn new() -> Self {
        Self
    }

    /// 返回该编解码器对应的编码记录。
    ///
    /// # 返回值
    /// 返回编码标识为 `FRAME_DELTA`、修订号为 1、不带参数的记录。
    pub const fn record(self) -> CodingRecord<'static> {
        CodingRecord::new(CodingId::FRAME_DELTA, 1, &[])
    }

    /// 从媒体编码记录恢复帧差分配置，并校验编码标识、修订号与参数。
    ///
    /// # 参数
    /// - `record`: 待解析的编码记录。
    ///
    /// # 返回值
    /// 校验通过时返回 `FrameDelta` 实例。
    ///
    /// # 错误
    /// 编码标识不是 `FRAME_DELTA`、修订号不是 1 或携带参数时返回
    /// `FrameDeltaError`。
    pub fn from_record(record: CodingRecord<'_>) -> Result<Self, FrameDeltaError> {
        if record.id() != CodingId::FRAME_DELTA {
            return Err(FrameDeltaError::UnexpectedCoding(record.id()));
        }
        if record.revision() != 1 {
            return Err(FrameDeltaError::UnsupportedRevision(record.revision()));
        }
        if !record.params().is_empty() {
            return Err(FrameDeltaError::UnexpectedParameters);
        }
        Ok(Self)
    }

    /// 最坏情况下的编码上界：每 64 个残差字节需要一个字面量控制字节。
    pub fn encoded_bound(self, byte_len: usize) -> Result<usize, FrameDeltaError> {
        let controls = byte_len
            .checked_add(MAX_LITERAL - 1)
            .ok_or(FrameDeltaError::SizeOverflow)?
            / MAX_LITERAL;
        byte_len
            .checked_add(controls)
            .ok_or(FrameDeltaError::SizeOverflow)
    }

    /// 校验长度并返回精确的编码字节数。
    ///
    /// # 参数
    /// - `reference`: 上一帧参考数据。
    /// - `current`: 当前帧数据，必须与 `reference` 等长。
    ///
    /// # 返回值
    /// 返回编码 `reference` 到 `current` 残差所需的字节数。
    ///
    /// # 错误
    /// 两个切片长度不同时返回 `FrameDeltaError::LengthMismatch`，编码长度
    /// 计算溢出时返回 `FrameDeltaError::SizeOverflow`。
    pub fn encoded_len(self, reference: &[u8], current: &[u8]) -> Result<usize, FrameDeltaError> {
        self.check_lengths(reference, current)?;
        Ok(self.encoding(reference, current)?.bytes)
    }

    /// 将一条确定性残差流编码到调用方存储中。
    ///
    /// 长度或输出容量错误时，完整输出保持不变。
    pub fn encode_into(
        self,
        reference: &[u8],
        current: &[u8],
        output: &mut [u8],
    ) -> Result<usize, FrameDeltaError> {
        self.check_lengths(reference, current)?;
        let encoding = self.encoding(reference, current)?;
        let needed = encoding.bytes;
        if output.len() < needed {
            return Err(FrameDeltaError::OutputTooSmall {
                needed,
                available: output.len(),
            });
        }
        self.emit(
            reference,
            current,
            encoding.threshold,
            &mut Emitter {
                output: Some(&mut output[..needed]),
                position: 0,
            },
        )?;
        Ok(needed)
    }

    /// 校验输入被精确消费，并核对重建后的字节数。
    pub fn plan(
        self,
        input: &[u8],
        decoded_len: usize,
    ) -> Result<FrameDeltaDecodePlan<'_>, FrameDeltaError> {
        let mut cursor = Cursor::new(input);
        let mut remaining = decoded_len;
        while remaining > 0 {
            let (block, count) = Self::read(&mut cursor)?;
            remaining = remaining
                .checked_sub(count)
                .ok_or(FrameDeltaError::OutputOverflow { remaining, count })?;
            if matches!(block, ResidualBlock::Literal(bytes) if bytes.len() != count) {
                return Err(FrameDeltaError::SizeOverflow);
            }
        }
        if !cursor.is_empty() {
            return Err(FrameDeltaError::TrailingData {
                offset: cursor.position,
            });
        }
        Ok(FrameDeltaDecodePlan { input, decoded_len })
    }

    /// 校验参考帧与当前帧长度一致。
    ///
    /// # 参数
    /// - `reference`: 参考帧字节。
    /// - `current`: 当前帧字节。
    ///
    /// # 错误
    /// 两个切片长度不同时返回 `FrameDeltaError::LengthMismatch`。
    fn check_lengths(self, reference: &[u8], current: &[u8]) -> Result<(), FrameDeltaError> {
        if reference.len() != current.len() {
            return Err(FrameDeltaError::LengthMismatch {
                reference: reference.len(),
                current: current.len(),
            });
        }
        Ok(())
    }

    /// 比较阈值 2 和 3 的编码长度，选择更小的编码方案。
    ///
    /// # 参数
    /// - `reference`: 参考帧字节。
    /// - `current`: 当前帧字节，须与 `reference` 等长。
    ///
    /// # 返回值
    /// 返回选定的阈值与对应编码长度。
    ///
    /// # 错误
    /// 编码过程中出现缓冲区错误时转换为 `FrameDeltaError` 返回。
    fn encoding(self, reference: &[u8], current: &[u8]) -> Result<Encoding, FrameDeltaError> {
        let mut two = Emitter::count();
        self.emit(reference, current, 2, &mut two)?;
        let mut three = Emitter::count();
        self.emit(reference, current, 3, &mut three)?;
        Ok(if two.position <= three.position {
            Encoding {
                threshold: 2,
                bytes: two.position,
            }
        } else {
            Encoding {
                threshold: 3,
                bytes: three.position,
            }
        })
    }

    /// 计算 `current[index] - reference[index]` 的模 256 残差。
    ///
    /// # 参数
    /// - `reference`: 参考帧字节。
    /// - `current`: 当前帧字节。
    /// - `index`: 要计算的位置索引。
    ///
    /// # 返回值
    /// 返回回绕减法的结果字节。
    fn residual(reference: &[u8], current: &[u8], index: usize) -> u8 {
        current[index].wrapping_sub(reference[index])
    }

    /// 从 `start` 开始统计连续相同的残差及其长度，最多 `MAX_REPEAT` 字节。
    ///
    /// # 参数
    /// - `reference`: 参考帧字节。
    /// - `current`: 当前帧字节。
    /// - `start`: 起始索引。
    /// - `end`: 独占结束索引。
    ///
    /// # 返回值
    /// 返回 `(残差值, 连续长度)`。
    fn run_until(self, reference: &[u8], current: &[u8], start: usize, end: usize) -> (u8, usize) {
        let residual = Self::residual(reference, current, start);
        let mut len = 1;
        while len < MAX_REPEAT
            && start + len < end
            && Self::residual(reference, current, start + len) == residual
        {
            len += 1;
        }
        (residual, len)
    }

    /// 将完整残差流按模式块、重复块与字面量块发射出去。
    ///
    /// # 参数
    /// - `reference`: 参考帧字节。
    /// - `current`: 当前帧字节。
    /// - `threshold`: 将短游程编码为重复块的最小长度。
    /// - `emitter`: 目标字节发射器。
    ///
    /// # 错误
    /// 发射器写入溢出时返回 `BufferError`。
    fn emit(
        self,
        reference: &[u8],
        current: &[u8],
        threshold: usize,
        emitter: &mut Emitter<'_>,
    ) -> Result<(), BufferError> {
        let mut index = 0;
        while index < current.len() {
            if let Some(pattern) = self.best_pattern(reference, current, index, threshold)? {
                emitter.put(&[PATTERN | (pattern.period - 1) as u8])?;
                emitter.put(&((pattern.repetitions - 2) as u16).to_le_bytes())?;
                for offset in 0..pattern.period {
                    emitter.put(&[Self::residual(reference, current, index + offset)])?;
                }
                index += pattern.period * pattern.repetitions;
                continue;
            }
            index =
                self.emit_base_block(reference, current, index, current.len(), threshold, emitter)?;
        }
        Ok(())
    }

    /// 发射一个基础块（全零/重复/字面量），并返回下一个未处理位置。
    ///
    /// # 参数
    /// - `reference`: 参考帧字节。
    /// - `current`: 当前帧字节。
    /// - `index`: 当前起始索引。
    /// - `end`: 独占结束索引。
    /// - `threshold`: 将短游程编码为重复块的最小长度。
    /// - `emitter`: 目标字节发射器。
    ///
    /// # 返回值
    /// 返回基础块结束后的下一个索引。
    ///
    /// # 错误
    /// 发射器写入溢出时返回 `BufferError`。
    fn emit_base_block(
        self,
        reference: &[u8],
        current: &[u8],
        mut index: usize,
        end: usize,
        threshold: usize,
        emitter: &mut Emitter<'_>,
    ) -> Result<usize, BufferError> {
        let (residual, run) = self.run_until(reference, current, index, end);
        if residual == 0 && run >= 2 {
            emitter.put(&[(run - 1) as u8])?;
            return Ok(index + run);
        }
        if run >= threshold {
            emitter.put(&[REPEAT | (run - 1) as u8, residual])?;
            return Ok(index + run);
        }
        let start = index;
        index += 1;
        while index < end && index - start < MAX_LITERAL {
            let (residual, run) = self.run_until(reference, current, index, end);
            if (residual == 0 && run >= 2) || run >= threshold {
                break;
            }
            index += 1;
        }
        emitter.put(&[LITERAL | (index - start - 1) as u8])?;
        for (&reference, &current) in reference[start..index].iter().zip(&current[start..index]) {
            emitter.put(&[current.wrapping_sub(reference)])?;
        }
        Ok(index)
    }

    /// 统计仅使用基础块编码 `start..end` 所需的字节数。
    ///
    /// # 参数
    /// - `reference`: 参考帧字节。
    /// - `current`: 当前帧字节。
    /// - `start`: 起始索引。
    /// - `end`: 独占结束索引。
    /// - `threshold`: 将短游程编码为重复块的最小长度。
    ///
    /// # 返回值
    /// 返回所需字节数。
    ///
    /// # 错误
    /// 编码计数过程中出现缓冲区错误时返回 `BufferError`。
    fn base_len(
        self,
        reference: &[u8],
        current: &[u8],
        start: usize,
        end: usize,
        threshold: usize,
    ) -> Result<usize, BufferError> {
        let mut emitter = Emitter::count();
        let mut index = start;
        while index < end {
            index =
                self.emit_base_block(reference, current, index, end, threshold, &mut emitter)?;
        }
        Ok(emitter.position)
    }

    /// 寻找节省字节最多的周期模式，返回其周期与重复次数。
    ///
    /// # 参数
    /// - `reference`: 参考帧字节。
    /// - `current`: 当前帧字节。
    /// - `start`: 搜索起始索引。
    /// - `threshold`: 将短游程编码为重复块的最小长度。
    ///
    /// # 返回值
    /// 找到更优模式时返回 `Some(Pattern)`，否则返回 `None`。
    ///
    /// # 错误
    /// 统计基础块长度时出现缓冲区错误则返回 `BufferError`。
    fn best_pattern(
        self,
        reference: &[u8],
        current: &[u8],
        start: usize,
        threshold: usize,
    ) -> Result<Option<Pattern>, BufferError> {
        let remaining = current.len() - start;
        let mut best: Option<(usize, Pattern)> = None;
        for period in 1..=MAX_PATTERN.min(remaining / 2) {
            let mut repetitions = 1;
            while repetitions < MAX_PATTERN_REPETITIONS && (repetitions + 1) * period <= remaining {
                let candidate = start + repetitions * period;
                let matches = (0..period).all(|offset| {
                    Self::residual(reference, current, candidate + offset)
                        == Self::residual(reference, current, start + offset)
                });
                if !matches {
                    break;
                }
                repetitions += 1;
            }
            if repetitions < 2 {
                continue;
            }
            let count = period * repetitions;
            let pattern_bytes = 3 + period;
            let base_bytes = self.base_len(reference, current, start, start + count, threshold)?;
            let Some(saving) = base_bytes.checked_sub(pattern_bytes) else {
                continue;
            };
            if saving == 0 {
                continue;
            }
            let pattern = Pattern {
                period,
                repetitions,
            };
            if best.is_none_or(|(best_saving, best_pattern)| {
                saving > best_saving
                    || (saving == best_saving
                        && (count > best_pattern.period * best_pattern.repetitions
                            || (count == best_pattern.period * best_pattern.repetitions
                                && period < best_pattern.period)))
            }) {
                best = Some((saving, pattern));
            }
        }
        Ok(best.map(|(_, pattern)| pattern))
    }

    /// 从游标读取一个残差块及其重建字节数。
    ///
    /// # 参数
    /// - `cursor`: 待读取的输入游标。
    ///
    /// # 返回值
    /// 返回残差块与对应的重建字节数。
    ///
    /// # 错误
    /// 控制字节保留位非零、输入截断、长度溢出或出现其他非法控制编码时返回
    /// `FrameDeltaError`。
    fn read<'a>(cursor: &mut Cursor<'a>) -> Result<(ResidualBlock<'a>, usize), FrameDeltaError> {
        let control = cursor.byte()?;
        if control & PATTERN == PATTERN {
            if control & 0x30 != 0 {
                return Err(FrameDeltaError::ReservedControl(control));
            }
            let period = usize::from(control & 0x0f) + 1;
            let count = cursor.take(2)?;
            let repetitions = usize::from(u16::from_le_bytes([count[0], count[1]])) + 2;
            let residuals = cursor.take(period)?;
            let count = period
                .checked_mul(repetitions)
                .ok_or(FrameDeltaError::SizeOverflow)?;
            Ok((ResidualBlock::Pattern(residuals, repetitions), count))
        } else if control & LITERAL != 0 {
            let count = usize::from(control & 0x3f) + 1;
            Ok((ResidualBlock::Literal(cursor.take(count)?), count))
        } else if control & REPEAT != 0 {
            let count = usize::from(control & 0x3f) + 1;
            Ok((ResidualBlock::Repeat(cursor.byte()?), count))
        } else {
            Ok((ResidualBlock::Zero, usize::from(control) + 1))
        }
    }
}

/// 不可变、已校验的残差流及其借用的预测参考。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameDeltaDecodePlan<'a> {
    input: &'a [u8],
    decoded_len: usize,
}

impl<'a> FrameDeltaDecodePlan<'a> {
    /// 返回已校验的残差输入切片。
    ///
    /// # 返回值
    /// 返回借用自解码计划的原始残差字节。
    pub const fn input(self) -> &'a [u8] {
        self.input
    }

    /// 返回重建后的字节数。
    ///
    /// # 返回值
    /// 返回解码计划记录的字节数。
    pub const fn decoded_len(self) -> usize {
        self.decoded_len
    }

    /// 将已验证字节重建到输出中，不分配内存，失败时也不部分写入。
    pub fn decode_into(
        self,
        reference: &[u8],
        output: &mut [u8],
    ) -> Result<usize, FrameDeltaError> {
        if reference.len() != self.decoded_len {
            return Err(FrameDeltaError::ReferenceLengthMismatch {
                expected: self.decoded_len,
                actual: reference.len(),
            });
        }
        if output.len() < self.decoded_len {
            return Err(FrameDeltaError::OutputTooSmall {
                needed: self.decoded_len,
                available: output.len(),
            });
        }
        output[..self.decoded_len].copy_from_slice(reference);
        self.apply_into(output)
    }

    /// 将残差应用到已经包含预测值的缓冲区。
    pub fn apply_into(self, output: &mut [u8]) -> Result<usize, FrameDeltaError> {
        self.apply_with(output, &mut ScalarFrameDelta)
    }

    /// 通过调用方选择的执行内核应用残差。
    pub fn apply_with(
        self,
        output: &mut [u8],
        kernel: &mut impl FrameDeltaKernel,
    ) -> Result<usize, FrameDeltaError> {
        if output.len() < self.decoded_len {
            return Err(FrameDeltaError::OutputTooSmall {
                needed: self.decoded_len,
                available: output.len(),
            });
        }
        let mut position = 0;
        self.for_each_block(|block, count| {
            let end = position + count;
            match block {
                ResidualBlock::Zero => {}
                ResidualBlock::Repeat(residual) => {
                    kernel.add_repeat(&mut output[position..end], residual);
                }
                ResidualBlock::Literal(residuals) => {
                    kernel.add_literals(&mut output[position..end], residuals);
                }
                ResidualBlock::Pattern(residuals, repetitions) => {
                    debug_assert_eq!(residuals.len() * repetitions, count);
                    kernel.add_pattern(&mut output[position..end], residuals);
                }
            }
            position = end;
        });
        Ok(self.decoded_len)
    }

    /// 遍历每个已验证的残差块及其重建字节数。
    ///
    /// # 参数
    /// - `consume`: 对每个残差块与重建字节数调用的回调。
    pub(crate) fn for_each_block(self, mut consume: impl FnMut(ResidualBlock<'_>, usize)) {
        let mut cursor = Cursor::new(self.input);
        while !cursor.is_empty() {
            let (residuals, count) =
                FrameDelta::read(&mut cursor).expect("validated frame-delta residual stream");
            consume(residuals, count);
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ResidualBlock<'a> {
    Zero,
    Repeat(u8),
    Literal(&'a [u8]),
    Pattern(&'a [u8], usize),
}

struct Encoding {
    threshold: usize,
    bytes: usize,
}

#[derive(Clone, Copy)]
struct Pattern {
    period: usize,
    repetitions: usize,
}

/// 无效的配置、残差流、预测参考或调用方输出。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FrameDeltaError {
    UnexpectedCoding(CodingId),
    UnsupportedRevision(u16),
    UnexpectedParameters,
    LengthMismatch { reference: usize, current: usize },
    ReferenceLengthMismatch { expected: usize, actual: usize },
    SizeOverflow,
    OutputTooSmall { needed: usize, available: usize },
    Truncated { offset: usize },
    ReservedControl(u8),
    OutputOverflow { remaining: usize, count: usize },
    TrailingData { offset: usize },
}

impl From<BufferError> for FrameDeltaError {
    /// 将缓冲区错误转换为帧差分错误。
    ///
    /// # 参数
    /// - `error`: 待转换的缓冲区错误。
    ///
    /// # 返回值
    /// 返回对应的 `FrameDeltaError` 变体。
    fn from(error: BufferError) -> Self {
        match error {
            BufferError::SizeOverflow => Self::SizeOverflow,
            BufferError::Truncated { offset } => Self::Truncated { offset },
        }
    }
}

#[cfg(test)]
mod tests;
