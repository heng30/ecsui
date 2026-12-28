use super::{
    CodingId,
    buffer::{BufferError, Cursor, Emitter},
};
use crate::{image::SampleLayout, media::CodingRecord};

/// 完整 RGB 像素操作码（`0x3e`）。
const RGB: u8 = 0x3e;
/// 完整 RGBA 像素操作码（`0x3f`）。
const RGBA: u8 = 0x3f;
/// 单条连续相同像素游程的最大长度。
const MAX_RUN: usize = 62;

#[cfg(test)]
mod tests;

/// 带颜色缓存、差分与上一游程的无损 RGB/RGBA 像素编码。
///
/// 每条流都会重置状态。输入与输出为紧凑的 RGB888 或 RGBA8888 样本；
/// 行填充、完整性与单元几何由调用方负责。
/// 这是 MIRX 样本流，不是标准 QOI 文件。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pixel {
    layout: SampleLayout,
}

impl Pixel {
    /// 为指定的紧凑样本布局创建像素编解码器。
    ///
    /// # 参数
    /// - `layout`: 仅支持 `SampleLayout::RGB888` 与 `SampleLayout::RGBA8888`。
    ///
    /// # 错误
    /// 布局不受支持时返回 `PixelError::UnsupportedLayout`。
    pub fn new(layout: SampleLayout) -> Result<Self, PixelError> {
        if !matches!(layout, SampleLayout::RGB888 | SampleLayout::RGBA8888) {
            return Err(PixelError::UnsupportedLayout(layout));
        }
        Ok(Self { layout })
    }

    /// 根据编码记录与样本布局校验并还原像素编解码器。
    ///
    /// # 参数
    /// - `record`: 编码记录，编码 ID 须为 `CodingId::PIXEL`、修订须为 1 且无参数。
    /// - `layout`: 样本布局，须受 `Pixel::new` 支持。
    ///
    /// # 错误
    /// 编码 ID、修订或参数不符时分别返回对应错误；布局不受支持时返回
    /// `PixelError::UnsupportedLayout`。
    pub fn from_record(record: CodingRecord<'_>, layout: SampleLayout) -> Result<Self, PixelError> {
        if record.id() != CodingId::PIXEL {
            return Err(PixelError::UnexpectedCoding(record.id()));
        }
        if record.revision() != 1 {
            return Err(PixelError::UnsupportedRevision(record.revision()));
        }
        if !record.params().is_empty() {
            return Err(PixelError::UnexpectedParameters);
        }
        Self::new(layout)
    }

    /// 返回该编解码器使用的样本布局。
    pub const fn layout(self) -> SampleLayout {
        self.layout
    }

    /// 返回该编解码器的规范 `CodingRecord`（PIXEL、修订 1、无参数）。
    pub const fn record(self) -> CodingRecord<'static> {
        CodingRecord::new(CodingId::PIXEL, 1, &[])
    }

    /// 计算 `pixel_count` 个样本的规范编码的受检上界。
    ///
    /// # 参数
    /// - `pixel_count`: 像素数量（不是字节数）。
    ///
    /// # 错误
    /// 乘法溢出时返回 `PixelError::SizeOverflow`。
    pub fn encoded_bound(self, pixel_count: usize) -> Result<usize, PixelError> {
        pixel_count
            .checked_mul(self.channels() + 1)
            .ok_or(PixelError::SizeOverflow)
    }

    /// 计算规范编码的精确字节数，不分配内存也不写入输出。
    pub fn encoded_len(self, samples: &[u8]) -> Result<usize, PixelError> {
        self.encode(samples, &mut Emitter::count())
    }

    /// 校验几何与精确容量后编码紧凑样本。
    ///
    /// 出错时输出保持不变；编码前缀之后的字节不会被触碰。
    /// 计数与输出使用同一个规范词法单元生成器。
    pub fn encode_into(self, samples: &[u8], output: &mut [u8]) -> Result<usize, PixelError> {
        let needed = self.encoded_len(samples)?;
        if output.len() < needed {
            return Err(PixelError::OutputTooSmall {
                needed,
                available: output.len(),
            });
        }
        self.encode(
            samples,
            &mut Emitter {
                output: Some(&mut output[..needed]),
                position: 0,
            },
        )
        .expect("validated pixel encoding");
        Ok(needed)
    }

    /// 在不写入输出的情况下校验完整独立流。
    ///
    /// 游程在验证阶段按记号检查而不展开。计划借用不可变输入，
    /// 无需可失败解析即可重放。
    /// 信任样本字节前必须单独校验媒体完整性。
    pub fn plan(self, input: &[u8], pixel_count: usize) -> Result<PixelDecodePlan<'_>, PixelError> {
        let decoded_len = pixel_count
            .checked_mul(self.channels())
            .ok_or(PixelError::SizeOverflow)?;
        let mut cursor = Cursor::new(input);
        let mut state = State::new(self);
        let mut remaining = pixel_count;
        while remaining > 0 {
            let (_, count) = state.read(&mut cursor)?;
            remaining = remaining
                .checked_sub(count)
                .ok_or(PixelError::RunOverflow { remaining, count })?;
        }
        if cursor.position != input.len() {
            return Err(PixelError::TrailingData {
                offset: cursor.position,
            });
        }
        Ok(PixelDecodePlan {
            codec: self,
            input,
            decoded_len,
        })
    }

    /// 返回单个像素的字节数（颜色格式的每像素位数除以 8）。
    fn channels(self) -> usize {
        usize::from(
            self.layout
                .color_format()
                .expect("pixel layout")
                .bits_per_pixel(),
        ) / 8
    }

    /// 将紧凑像素样本编码并写入发射器，返回写入的字节数。
    ///
    /// # 参数
    /// - `samples`: 紧凑像素样本切片。
    /// - `emitter`: 输出发射器，可处于计数模式或写入模式。
    ///
    /// # 错误
    /// 样本长度不是单像素字节数的整数倍时返回 `PixelError::PartialPixel`；
    /// 缓冲错误转换为 `PixelError::SizeOverflow` 或 `PixelError::Truncated`。
    fn encode(self, samples: &[u8], emitter: &mut Emitter<'_>) -> Result<usize, PixelError> {
        let channels = self.channels();
        if !samples.len().is_multiple_of(channels) {
            return Err(PixelError::PartialPixel {
                bytes: samples.len(),
                channels: channels as u8,
            });
        }
        let pixels = samples.len() / channels;
        let mut state = State::new(self);
        let mut index = 0;
        while index < pixels {
            let value = self.sample(samples, index);
            if value == state.previous {
                let mut run = 1;
                while run < MAX_RUN
                    && run < pixels - index
                    && self.sample(samples, index + run) == value
                {
                    run += 1;
                }
                emitter.put(&[(run - 1) as u8])?;
                state.remember(value);
                index += run;
                continue;
            }
            let slot = State::slot(value);
            if state.cache[slot] == value {
                emitter.put(&[0x40 | slot as u8])?;
            } else if value[3] != state.previous[3] {
                emitter.put(&[RGBA])?;
                emitter.put(&value)?;
            } else {
                let dr = value[0].wrapping_sub(state.previous[0]) as i8 as i16;
                let dg = value[1].wrapping_sub(state.previous[1]) as i8 as i16;
                let db = value[2].wrapping_sub(state.previous[2]) as i8 as i16;
                let rg = (dr - dg) as i8 as i16;
                let bg = (db - dg) as i8 as i16;
                if (-2..=1).contains(&dr) && (-2..=1).contains(&dg) && (-2..=1).contains(&db) {
                    emitter.put(&[0x80
                        | ((dr + 2) as u8) << 4
                        | ((dg + 2) as u8) << 2
                        | (db + 2) as u8])?;
                } else if (-32..=31).contains(&dg)
                    && (-8..=7).contains(&rg)
                    && (-8..=7).contains(&bg)
                {
                    emitter.put(&[
                        0xc0 | (dg + 32) as u8,
                        ((rg + 8) as u8) << 4 | (bg + 8) as u8,
                    ])?;
                } else {
                    emitter.put(&[RGB])?;
                    emitter.put(&value[..3])?;
                }
            }
            state.remember(value);
            index += 1;
        }
        Ok(emitter.position)
    }

    /// 从紧凑样本切片中读取第 `index` 个像素的四通道值（RGB 的 alpha 固定为 255）。
    ///
    /// # 参数
    /// - `bytes`: 紧凑像素字节切片。
    /// - `index`: 像素下标，须小于像素总数。
    fn sample(self, bytes: &[u8], index: usize) -> [u8; 4] {
        let channels = self.channels();
        let sample = &bytes[index * channels..(index + 1) * channels];
        [
            sample[0],
            sample[1],
            sample[2],
            if channels == 4 { sample[3] } else { 255 },
        ]
    }
}

/// 已校验的独立像素流及其精确紧凑输出大小。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PixelDecodePlan<'a> {
    codec: Pixel,
    input: &'a [u8],
    decoded_len: usize,
}
impl<'a> PixelDecodePlan<'a> {
    /// 返回该计划使用的像素编解码器。
    pub const fn codec(self) -> Pixel {
        self.codec
    }
    /// 返回该计划借用的编码输入。
    pub const fn input(self) -> &'a [u8] {
        self.input
    }
    /// 返回解码后样本的精确字节数。
    pub const fn decoded_len(self) -> usize {
        self.decoded_len
    }
    /// 返回解码后的像素数量。
    pub fn pixel_count(self) -> usize {
        self.decoded_len / self.codec.channels()
    }

    /// 不分配内存地写出紧凑样本，并保留输出后缀不变。
    ///
    /// 所有可失败检查均先于写入。容量检查失败时目标保持不变；
    /// 畸形流不会生成此计划。
    pub fn decode_into(self, output: &mut [u8]) -> Result<usize, PixelError> {
        if output.len() < self.decoded_len {
            return Err(PixelError::OutputTooSmall {
                needed: self.decoded_len,
                available: output.len(),
            });
        }
        let channels = self.codec.channels();
        let mut position = 0;
        self.for_each_run(|value, count| {
            let end = position + count * channels;
            for target in output[position..end].chunks_exact_mut(channels) {
                target.copy_from_slice(&value[..channels]);
            }
            position = end;
        });
        Ok(self.decoded_len)
    }

    /// 按游程遍历已校验流，对每个游程调用 `consume(像素值, 像素数量)`。
    ///
    /// # 参数
    /// - `consume`: 接收四通道像素值与游程长度的回调。
    ///
    /// # Panic
    /// 输入必须由 `plan` 校验；否则内部 `expect` 会 panic。
    pub(crate) fn for_each_run(self, mut consume: impl FnMut([u8; 4], usize)) {
        let mut state = State::new(self.codec);
        let mut cursor = Cursor::new(self.input);
        while cursor.position < self.input.len() {
            let (value, count) = state.read(&mut cursor).expect("validated pixel stream");
            consume(value, count);
        }
    }
}

/// 无效的像素配置、样本几何、位流或调用方缓冲区。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PixelError {
    UnsupportedLayout(SampleLayout),
    UnexpectedCoding(CodingId),
    UnsupportedRevision(u16),
    UnexpectedParameters,
    PartialPixel { bytes: usize, channels: u8 },
    SizeOverflow,
    OutputTooSmall { needed: usize, available: usize },
    Truncated { offset: usize },
    InvalidOpcode { offset: usize, opcode: u8 },
    InvalidAlpha { offset: usize },
    RunOverflow { remaining: usize, count: usize },
    TrailingData { offset: usize },
}

struct State {
    codec: Pixel,
    previous: [u8; 4],
    cache: [[u8; 4]; 64],
}
impl State {
    /// 用指定编解码器初始化状态：上一像素为不透明黑，颜色缓存清零。
    fn new(codec: Pixel) -> Self {
        Self {
            codec,
            previous: [0, 0, 0, 255],
            cache: [[0; 4]; 64],
        }
    }
    /// 计算像素在 64 槽颜色缓存中的哈希槽位。
    ///
    /// # 参数
    /// - `value`: 四通道像素值。
    fn slot(value: [u8; 4]) -> usize {
        (usize::from(value[0]) * 3
            + usize::from(value[1]) * 5
            + usize::from(value[2]) * 7
            + usize::from(value[3]) * 11)
            & 63
    }
    /// 记录刚处理过的像素：更新上一像素并写入颜色缓存。
    ///
    /// # 参数
    /// - `value`: 要记住的四通道像素值。
    fn remember(&mut self, value: [u8; 4]) {
        self.previous = value;
        self.cache[Self::slot(value)] = value;
    }
    /// 从游标读取一个像素或游程操作码并更新解码状态。
    ///
    /// # 参数
    /// - `cursor`: 输入字节游标。
    ///
    /// # 错误
    /// 输入截断、操作码非法或 RGB 模式下 alpha 非 255 时返回对应错误。
    fn read(&mut self, cursor: &mut Cursor<'_>) -> Result<([u8; 4], usize), PixelError> {
        let offset = cursor.position;
        let op = cursor.byte()?;
        let mut value = self.previous;
        let mut count = 1;
        match op {
            RGB => value[..3].copy_from_slice(cursor.take(3)?),
            RGBA => {
                if self.codec.channels() != 4 {
                    return Err(PixelError::InvalidOpcode { offset, opcode: op });
                }
                value.copy_from_slice(cursor.take(4)?);
            }
            0..=0x3d => count = usize::from(op) + 1,
            0x40..=0x7f => value = self.cache[usize::from(op & 63)],
            0x80..=0xbf => {
                value[0] = value[0].wrapping_add(((op >> 4) & 3).wrapping_sub(2));
                value[1] = value[1].wrapping_add(((op >> 2) & 3).wrapping_sub(2));
                value[2] = value[2].wrapping_add((op & 3).wrapping_sub(2));
            }
            _ => {
                let green = (op & 63).wrapping_sub(32);
                let deltas = cursor.byte()?;
                value[0] = value[0]
                    .wrapping_add(green)
                    .wrapping_add((deltas >> 4).wrapping_sub(8));
                value[1] = value[1].wrapping_add(green);
                value[2] = value[2]
                    .wrapping_add(green)
                    .wrapping_add((deltas & 15).wrapping_sub(8));
            }
        }
        if self.codec.channels() == 3 && value[3] != 255 {
            return Err(PixelError::InvalidAlpha { offset });
        }
        self.remember(value);
        Ok((value, count))
    }
}

impl From<BufferError> for PixelError {
    /// 将缓冲区错误转换为像素错误。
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
