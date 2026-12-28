use super::{
    CodingId,
    buffer::{BufferError, Cursor, Emitter},
};
use crate::media::CodingRecord;

#[cfg(test)]
mod tests;

/// 定宽字节元素的无损字面量/游程编码。
///
/// 元素大小默认为 1 字节，可选 2、3 或 4 字节。
/// 不隐含样本布局、行边界、颜色转换或历史状态。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rle {
    element: u8,
}
impl Default for Rle {
    /// 返回使用默认元素大小（1 字节）的 RLE 编解码器。
    fn default() -> Self {
        Self::new()
    }
}

impl Rle {
    /// 创建使用默认元素大小（1 字节）的 RLE 编解码器。
    pub const fn new() -> Self {
        Self { element: 1 }
    }
    /// 设置每个元素的字节宽度并返回更新后的编解码器。
    ///
    /// # 参数
    /// - `bytes`: 元素字节宽度，允许范围为 1..=4。
    ///
    /// # 错误
    /// 宽度超出范围时返回 `RleError::InvalidElementSize`。
    pub fn with_element_size(mut self, bytes: u8) -> Result<Self, RleError> {
        if !(1..=4).contains(&bytes) {
            return Err(RleError::InvalidElementSize(bytes));
        }
        self.element = bytes;
        Ok(self)
    }
    /// 返回每个元素的字节宽度。
    pub const fn element_size(self) -> u8 {
        self.element
    }
    /// 返回与当前元素大小匹配的规范 `CodingRecord`；1 字节时省略参数。
    pub const fn record(self) -> CodingRecord<'static> {
        let params: &[u8] = match self.element {
            1 => &[],
            2 => &[2],
            3 => &[3],
            _ => &[4],
        };
        CodingRecord::new(CodingId::RLE, 1, params)
    }
    /// 根据编码记录还原 RLE 编解码器配置。
    ///
    /// # 参数
    /// - `record`: 编码记录，编码 ID 须为 `CodingId::RLE` 且修订须为 1。
    ///
    /// # 错误
    /// 编码 ID、修订或参数不符时返回对应错误。
    pub fn from_record(record: CodingRecord<'_>) -> Result<Self, RleError> {
        if record.id() != CodingId::RLE {
            return Err(RleError::UnexpectedCoding(record.id()));
        }
        if record.revision() != 1 {
            return Err(RleError::UnsupportedRevision(record.revision()));
        }
        match record.params() {
            [] => Ok(Self::new()),
            [size @ 2..=4] => Self::new().with_element_size(*size),
            _ => Err(RleError::UnexpectedParameters),
        }
    }

    /// 保守上界：输入字节数加上每个输入元素一个控制字节。
    pub fn encoded_bound(self, bytes: usize) -> Result<usize, RleError> {
        bytes
            .checked_add(self.element_count(bytes)?)
            .ok_or(RleError::SizeOverflow)
    }

    /// 返回阈值二与阈值三两种规范流中较小者的精确大小。
    pub fn encoded_len(self, input: &[u8]) -> Result<usize, RleError> {
        Ok(self.encoding(input)?.bytes)
    }

    /// 在写出较小者之前先统计两种字面量/游程候选项。
    ///
    /// 不分配临时编码。出错时输出保持不变；
    /// 成功时只写入编码前缀。大小相等时选择阈值二。
    pub fn encode_into(self, input: &[u8], output: &mut [u8]) -> Result<usize, RleError> {
        let encoding = self.encoding(input)?;
        if output.len() < encoding.bytes {
            return Err(RleError::OutputTooSmall {
                needed: encoding.bytes,
                available: output.len(),
            });
        }
        self.emit(
            input,
            encoding.threshold,
            &mut Emitter {
                output: Some(&mut output[..encoding.bytes]),
                position: 0,
            },
        )
        .expect("validated RLE encoding");
        Ok(encoding.bytes)
    }

    /// 在写入前校验精确的输入消耗与解码字节数。
    pub fn plan(self, input: &[u8], decoded_len: usize) -> Result<RleDecodePlan<'_>, RleError> {
        self.element_count(decoded_len)?;
        let mut cursor = Cursor::new(input);
        let mut remaining = decoded_len;
        while remaining > 0 {
            let (bytes, repeat) = self.read(&mut cursor)?;
            let count = bytes.len() * repeat;
            remaining = remaining
                .checked_sub(count)
                .ok_or(RleError::OutputOverflow { remaining, count })?;
        }
        if cursor.position != input.len() {
            return Err(RleError::TrailingData {
                offset: cursor.position,
            });
        }
        Ok(RleDecodePlan {
            codec: self,
            input,
            decoded_len,
        })
    }

    /// 将字节数换算为元素个数，并校验其为元素大小的整数倍。
    ///
    /// # 参数
    /// - `bytes`: 以字节计的长度。
    ///
    /// # 错误
    /// 不能整除时返回 `RleError::PartialElement`。
    fn element_count(self, bytes: usize) -> Result<usize, RleError> {
        let size = usize::from(self.element);
        if !bytes.is_multiple_of(size) {
            return Err(RleError::PartialElement {
                bytes,
                element_size: self.element,
            });
        }
        Ok(bytes / size)
    }
    /// 分别计数阈值二与阈值三两种候选编码，返回较小者的编码参数。
    ///
    /// # 参数
    /// - `input`: 待编码的原始字节切片。
    ///
    /// # 错误
    /// 输入长度不是元素大小整数倍时返回 `RleError::PartialElement`。
    fn encoding(self, input: &[u8]) -> Result<Encoding, RleError> {
        self.element_count(input.len())?;
        let mut two = Emitter::count();
        self.emit(input, 2, &mut two)?;
        let mut three = Emitter::count();
        self.emit(input, 3, &mut three)?;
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
    /// 计算从第 `index` 个元素开始、上限 128 的连续相同元素数量。
    ///
    /// # 参数
    /// - `input`: 原始字节切片。
    /// - `index`: 起始元素下标。
    /// - `count`: 总元素个数。
    ///
    /// # 返回值
    /// 游程长度（元素个数），范围为 1..=128。
    fn run(self, input: &[u8], index: usize, count: usize) -> usize {
        let size = usize::from(self.element);
        let value = &input[index * size..(index + 1) * size];
        let mut len = 1;
        while len < 128
            && len < count - index
            && &input[(index + len) * size..(index + len + 1) * size] == value
        {
            len += 1;
        }
        len
    }
    /// 按给定阈值将输入编码为字面量与游程并写入发射器。
    ///
    /// # 参数
    /// - `input`: 待编码的原始字节切片。
    /// - `threshold`: 将连续元素视为游程的最小长度（2 或 3）。
    /// - `emitter`: 输出发射器，可处于计数模式或写入模式。
    ///
    /// # 错误
    /// 输出字节数溢出或容量不足时返回 `BufferError`。
    fn emit(
        self,
        input: &[u8],
        threshold: usize,
        emitter: &mut Emitter<'_>,
    ) -> Result<(), BufferError> {
        let size = usize::from(self.element);
        let count = input.len() / size;
        let mut index = 0;
        while index < count {
            let run = self.run(input, index, count);
            if run >= threshold {
                emitter.put(&[0x80 | (run - 1) as u8])?;
                emitter.put(&input[index * size..(index + 1) * size])?;
                index += run;
            } else {
                let start = index;
                index += 1;
                while index < count
                    && index - start < 128
                    && self.run(input, index, count) < threshold
                {
                    index += 1;
                }
                emitter.put(&[(index - start - 1) as u8])?;
                emitter.put(&input[start * size..index * size])?;
            }
        }
        Ok(())
    }
    /// 从游标读取一个字面量或游程块，返回元素字节切片与重复次数。
    ///
    /// # 参数
    /// - `cursor`: 输入字节游标。
    ///
    /// # 返回值
    /// `(bytes, repeat)`：`bytes` 为元素字节切片，`repeat` 为该块重复次数。
    ///
    /// # 错误
    /// 输入截断或读取溢出时返回对应的 `RleError`。
    fn read<'a>(self, cursor: &mut Cursor<'a>) -> Result<(&'a [u8], usize), RleError> {
        let op = cursor.byte()?;
        let count = usize::from(op & 127) + 1;
        let size = usize::from(self.element);
        if op & 128 == 0 {
            Ok((cursor.take(count * size)?, 1))
        } else {
            Ok((cursor.take(size)?, count))
        }
    }
}

struct Encoding {
    threshold: usize,
    bytes: usize,
}

/// 不可变的已校验 RLE 流及其精确的调用方输出要求。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RleDecodePlan<'a> {
    codec: Rle,
    input: &'a [u8],
    decoded_len: usize,
}
impl<'a> RleDecodePlan<'a> {
    /// 返回该计划使用的 RLE 编解码器。
    pub const fn codec(self) -> Rle {
        self.codec
    }
    /// 返回该计划借用的编码输入。
    pub const fn input(self) -> &'a [u8] {
        self.input
    }
    /// 返回解码后的精确字节数。
    pub const fn decoded_len(self) -> usize {
        self.decoded_len
    }
    /// 重放已校验的块，不分配内存，也不会在失败时写入部分输出。
    pub fn decode_into(self, output: &mut [u8]) -> Result<usize, RleError> {
        if output.len() < self.decoded_len {
            return Err(RleError::OutputTooSmall {
                needed: self.decoded_len,
                available: output.len(),
            });
        }
        let mut position = 0;
        self.for_each_block(|bytes, repeat| {
            let end = position + bytes.len() * repeat;
            let block = &mut output[position..end];
            if repeat == 1 {
                block.copy_from_slice(bytes);
            } else if let [value] = bytes {
                block.fill(*value);
            } else {
                for element in block.chunks_exact_mut(bytes.len()) {
                    element.copy_from_slice(bytes);
                }
            }
            position = end;
        });
        Ok(self.decoded_len)
    }
    /// 按块遍历已校验的 RLE 流，对每个块调用 `consume(元素字节, 重复次数)`。
    ///
    /// # 参数
    /// - `consume`: 接收元素字节切片与重复次数的回调。
    ///
    /// # Panic
    /// 输入必须由 `plan` 校验；否则内部 `expect` 会 panic。
    pub(crate) fn for_each_block(self, mut consume: impl FnMut(&[u8], usize)) {
        let mut cursor = Cursor::new(self.input);
        while cursor.position < self.input.len() {
            let (bytes, repeat) = self.codec.read(&mut cursor).expect("validated RLE stream");
            consume(bytes, repeat);
        }
    }
}

/// 无效的 RLE 配置、元素几何、位流或调用方缓冲区。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RleError {
    InvalidElementSize(u8),
    UnexpectedCoding(CodingId),
    UnsupportedRevision(u16),
    UnexpectedParameters,
    PartialElement { bytes: usize, element_size: u8 },
    SizeOverflow,
    OutputTooSmall { needed: usize, available: usize },
    Truncated { offset: usize },
    OutputOverflow { remaining: usize, count: usize },
    TrailingData { offset: usize },
}
impl From<BufferError> for RleError {
    /// 将缓冲区错误转换为 RLE 错误。
    ///
    /// # 参数
    /// - `error`: 缓冲区层的错误。
    fn from(error: BufferError) -> Self {
        match error {
            BufferError::SizeOverflow => Self::SizeOverflow,
            BufferError::Truncated { offset } => Self::Truncated { offset },
        }
    }
}
