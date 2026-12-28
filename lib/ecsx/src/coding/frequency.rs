use super::{
    CodingId,
    buffer::{BufferError, Cursor, Emitter},
};
use crate::{image::SampleLayout, media::CodingRecord};

#[cfg(test)]
mod tests;

/// 频域变换使用的块边长。
const BLOCK: usize = 8;
/// 单个块中的系数数量。
const COEFFICIENTS: usize = BLOCK * BLOCK;
/// 单个块允许的最大分量数。
const MAX_COMPONENTS: usize = 4;

/// 一个修订版为 1 的频率配置。
///
/// 可逆流能精确重建所有被接受的样本。量化流携带 1 到 100 的显式质量参数；
/// 无论质量如何，alpha 与索引都保持无损。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Frequency {
    quality: Option<u8>,
}

impl Frequency {
    /// 创建无损可逆的频率配置。
    ///
    /// # 返回值
    /// 返回 `quality` 为 `None` 的 `Frequency`。
    pub const fn reversible() -> Self {
        Self { quality: None }
    }

    /// 用 `1..=100` 的质量参数创建量化频率配置。
    ///
    /// # 参数
    /// - `quality`: 量化质量，有效范围为 `1..=100`。
    ///
    /// # 返回值
    /// 返回携带该质量参数的 `Frequency`。
    ///
    /// # 错误
    /// `quality` 等于 0 或大于 100 时返回 `FrequencyError::InvalidQuality`。
    pub fn quantized(quality: u8) -> Result<Self, FrequencyError> {
        if !(1..=100).contains(&quality) {
            return Err(FrequencyError::InvalidQuality(quality));
        }
        Ok(Self {
            quality: Some(quality),
        })
    }

    /// 判断当前配置是否为无损可逆模式。
    ///
    /// # 返回值
    /// 无质量参数时返回 `true`，否则返回 `false`。
    pub const fn is_reversible(self) -> bool {
        self.quality.is_none()
    }

    /// 返回量化质量；可逆模式返回 `None`。
    ///
    /// # 返回值
    /// 量化配置返回 `Some(quality)`，可逆配置返回 `None`。
    pub const fn quality(self) -> Option<u8> {
        self.quality
    }

    /// 返回该配置对应的编码标识。
    ///
    /// # 返回值
    /// 可逆模式返回 `CodingId::FREQUENCY_REVERSIBLE`，量化模式返回
    /// `CodingId::FREQUENCY_QUANTIZED`。
    pub const fn coding_id(self) -> CodingId {
        match self.quality {
            None => CodingId::FREQUENCY_REVERSIBLE,
            Some(_) => CodingId::FREQUENCY_QUANTIZED,
        }
    }

    /// 写入配置参数，并返回借用该存储的编码记录。
    ///
    /// 可逆编码借用空前缀；量化编码写入一个字节的质量值。这样记录无需分配，
    /// 也不会把参数所有权隐藏在编码值内部。
    pub fn record_into<'a>(self, params: &'a mut [u8; 1]) -> CodingRecord<'a> {
        let bytes = match self.quality {
            None => &params[..0],
            Some(quality) => {
                params[0] = quality;
                &params[..1]
            }
        };
        CodingRecord::new(self.coding_id(), 1, bytes)
    }

    /// 从编码记录恢复频率配置，并校验编码标识、修订号与参数格式。
    ///
    /// # 参数
    /// - `record`: 待解析的编码记录。
    ///
    /// # 返回值
    /// 校验通过时返回对应的 `Frequency`。
    ///
    /// # 错误
    /// 编码标识不属于频率编码、修订号不是 1、参数数量或质量值非法时返回
    /// `FrequencyError`。
    pub fn from_record(record: CodingRecord<'_>) -> Result<Self, FrequencyError> {
        if !matches!(
            record.id(),
            CodingId::FREQUENCY_REVERSIBLE | CodingId::FREQUENCY_QUANTIZED
        ) {
            return Err(FrequencyError::UnexpectedCoding(record.id()));
        }
        if record.revision() != 1 {
            return Err(FrequencyError::UnsupportedRevision {
                coding: record.id(),
                revision: record.revision(),
            });
        }
        match record.id() {
            CodingId::FREQUENCY_REVERSIBLE => {
                if !record.params().is_empty() {
                    return Err(FrequencyError::UnexpectedParameters(record.id()));
                }
                Ok(Self::reversible())
            }
            CodingId::FREQUENCY_QUANTIZED => match record.params() {
                [quality] => Self::quantized(*quality),
                _ => Err(FrequencyError::UnexpectedParameters(record.id())),
            },
            _ => unreachable!("coding identifier checked above"),
        }
    }

    /// 保守的规范编码上界：每个系数需要一个控制字节加一个五字节有符号值。
    /// 实际编码器产生的系数明显更小。
    pub fn encoded_bound(self, geometry: FrequencyGeometry) -> Result<usize, FrequencyError> {
        geometry
            .coefficient_count()?
            .checked_mul(6)
            .ok_or(FrequencyError::SizeOverflow)
    }

    /// 在不分配内存、不修改输出的情况下统计精确的规范编码字节数。
    pub fn encoded_len(
        self,
        geometry: FrequencyGeometry,
        samples: &[u8],
    ) -> Result<usize, FrequencyError> {
        let mut emitter = Emitter::count();
        self.encode(geometry, samples, &mut emitter)?;
        Ok(emitter.position)
    }

    /// 将紧密排列的平面样本编码为确定性系数流。
    ///
    /// 所有写入之前先完成校验与精确长度计算。输出后缀保持不变，任何错误都会使
    /// 整个输出保持不变。
    pub fn encode_into(
        self,
        geometry: FrequencyGeometry,
        samples: &[u8],
        output: &mut [u8],
    ) -> Result<usize, FrequencyError> {
        let needed = self.encoded_len(geometry, samples)?;
        if output.len() < needed {
            return Err(FrequencyError::OutputTooSmall {
                needed,
                available: output.len(),
            });
        }
        self.encode(
            geometry,
            samples,
            &mut Emitter {
                output: Some(&mut output[..needed]),
                position: 0,
            },
        )?;
        Ok(needed)
    }

    /// 校验一条精确的平面流及其重建样本范围。
    pub fn plan<'a>(
        self,
        input: &'a [u8],
        geometry: FrequencyGeometry,
    ) -> Result<FrequencyDecodePlan<'a>, FrequencyError> {
        let mut cursor = Cursor::new(input);
        self.replay(geometry, &mut cursor, None)?;
        if !cursor.is_empty() {
            return Err(FrequencyError::TrailingData {
                offset: cursor.position,
            });
        }
        Ok(FrequencyDecodePlan {
            codec: self,
            geometry,
            input,
        })
    }

    /// 校验平面流前缀，并返回解码计划与已消费的字节数。
    ///
    /// # 参数
    /// - `input`: 待校验的编码字节。
    /// - `geometry`: 解码平面的几何信息。
    ///
    /// # 返回值
    /// 返回仅借用已消费前缀的 `FrequencyDecodePlan` 及消费字节数。
    ///
    /// # 错误
    /// 前缀中的系数流非法或样本范围不匹配时返回 `FrequencyError`。
    pub(crate) fn plan_prefix<'a>(
        self,
        input: &'a [u8],
        geometry: FrequencyGeometry,
    ) -> Result<(FrequencyDecodePlan<'a>, usize), FrequencyError> {
        let mut cursor = Cursor::new(input);
        self.replay(geometry, &mut cursor, None)?;
        let consumed = cursor.position;
        Ok((
            FrequencyDecodePlan {
                codec: self,
                geometry,
                input: &input[..consumed],
            },
            consumed,
        ))
    }

    /// 校验样本长度，按块执行正变换、量化并发射系数。
    ///
    /// # 参数
    /// - `geometry`: 编码平面的几何信息。
    /// - `samples`: 紧密排列的样本切片，长度须等于解码长度。
    /// - `emitter`: 目标系数发射器。
    ///
    /// # 错误
    /// 样本长度不匹配返回 `FrequencyError::SampleLengthMismatch`；量化溢出、
    /// 系数溢出或发射写入失败时返回对应错误。
    fn encode(
        self,
        geometry: FrequencyGeometry,
        samples: &[u8],
        emitter: &mut Emitter<'_>,
    ) -> Result<(), FrequencyError> {
        let expected = geometry.decoded_len()?;
        if samples.len() != expected {
            return Err(FrequencyError::SampleLengthMismatch {
                expected,
                actual: samples.len(),
            });
        }
        let blocks_x = geometry.width.div_ceil(BLOCK as u32);
        let blocks_y = geometry.height.div_ceil(BLOCK as u32);
        for block_y in 0..blocks_y {
            for block_x in 0..blocks_x {
                for component in 0..geometry.components {
                    let mut values = [0i64; COEFFICIENTS];
                    geometry.load_component(samples, block_x, block_y, component, &mut values);
                    forward_2d(&mut values);
                    for (index, coefficient) in values.iter_mut().enumerate() {
                        *coefficient = self.quantize(*coefficient, geometry, component, index)?;
                    }
                    emit_coefficients(&values, emitter)?;
                }
            }
        }
        Ok(())
    }

    /// 读取系数流、执行反量化与逆变换，并按需写回重建样本。
    ///
    /// # 参数
    /// - `geometry`: 解码平面的几何信息。
    /// - `cursor`: 系数流游标。
    /// - `output`: 可选的输出平面；为 `None` 时只校验不写出。
    ///
    /// # 错误
    /// 系数流截断、取值非法、反量化溢出或精确重建越界时返回
    /// `FrequencyError`。
    fn replay(
        self,
        geometry: FrequencyGeometry,
        cursor: &mut Cursor<'_>,
        mut output: Option<&mut [u8]>,
    ) -> Result<(), FrequencyError> {
        let blocks_x = geometry.width.div_ceil(BLOCK as u32);
        let blocks_y = geometry.height.div_ceil(BLOCK as u32);
        for block_y in 0..blocks_y {
            for block_x in 0..blocks_x {
                let mut components = [[0i64; COEFFICIENTS]; MAX_COMPONENTS];
                for component in 0..geometry.components {
                    let values = &mut components[usize::from(component)];
                    read_coefficients(cursor, values)?;
                    for (index, coefficient) in values.iter_mut().enumerate() {
                        *coefficient = self.dequantize(*coefficient, geometry, component, index)?;
                    }
                    inverse_2d(values);
                }
                geometry.store_block(
                    &components,
                    block_x,
                    block_y,
                    self.is_reversible(),
                    output.as_deref_mut(),
                )?;
            }
        }
        Ok(())
    }

    /// 按给定步长对系数四舍五入量化，并检查溢出。
    ///
    /// # 参数
    /// - `coefficient`: 待量化的变换系数。
    /// - `geometry`: 提供分量与步长计算的平面几何。
    /// - `component`: 分量索引。
    /// - `index`: 块内系数索引。
    ///
    /// # 返回值
    /// 返回量化后的系数值。
    ///
    /// # 错误
    /// 绝对值、取整加法或结果转换溢出时返回
    /// `FrequencyError::CoefficientOverflow`。
    fn quantize(
        self,
        coefficient: i64,
        geometry: FrequencyGeometry,
        component: u8,
        index: usize,
    ) -> Result<i64, FrequencyError> {
        let step = i64::from(self.step(geometry, component, index));
        let magnitude = coefficient
            .checked_abs()
            .ok_or(FrequencyError::CoefficientOverflow)?;
        let value = magnitude
            .checked_add(step / 2)
            .ok_or(FrequencyError::CoefficientOverflow)?
            / step;
        let value = if coefficient < 0 { -value } else { value };
        i32::try_from(value)
            .map(i64::from)
            .map_err(|_| FrequencyError::CoefficientOverflow)
    }

    /// 将系数乘以步长反量化，并检查溢出。
    ///
    /// # 参数
    /// - `coefficient`: 待反量化的系数。
    /// - `geometry`: 提供分量与步长计算的平面几何。
    /// - `component`: 分量索引。
    /// - `index`: 块内系数索引。
    ///
    /// # 返回值
    /// 返回反量化后的系数值。
    ///
    /// # 错误
    /// 乘法溢出时返回 `FrequencyError::CoefficientOverflow`。
    fn dequantize(
        self,
        coefficient: i64,
        geometry: FrequencyGeometry,
        component: u8,
        index: usize,
    ) -> Result<i64, FrequencyError> {
        coefficient
            .checked_mul(i64::from(self.step(geometry, component, index)))
            .ok_or(FrequencyError::CoefficientOverflow)
    }

    /// 计算指定分量的量化步长；无损或受保护分量返回 1。
    ///
    /// # 参数
    /// - `geometry`: 平面几何与分量信息。
    /// - `component`: 分量索引。
    /// - `index`: 块内系数索引。
    ///
    /// # 返回值
    /// 返回至少为 1 的量化步长。
    fn step(self, geometry: FrequencyGeometry, component: u8, index: usize) -> u16 {
        let Some(quality) = self.quality else {
            return 1;
        };
        if index == 0 || geometry.lossless_components & (1 << component) != 0 {
            return 1;
        }
        let x = index % BLOCK;
        let y = index / BLOCK;
        let extent = x.max(y);
        let band_weight = if extent <= 1 {
            1u16
        } else if extent <= 3 {
            2
        } else {
            4
        };
        let component_weight = if geometry.is_chroma_component(component) {
            2u16
        } else {
            1
        };
        let loss = u16::from(101 - quality);
        1 + (loss * band_weight * component_weight).div_ceil(32)
    }
}

/// 单个编码平面的紧致尺寸与分量解释。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrequencyGeometry {
    layout: SampleLayout,
    plane_index: u8,
    width: u32,
    height: u32,
    components: u8,
    color: ColorTransform,
    lossless_components: u8,
    planar_chroma: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ColorTransform {
    None,
    Rgb,
    Bgr,
}

impl FrequencyGeometry {
    /// 定义一个局部平面。宽高是平面或单元的尺寸，而不是父表面的尺寸。
    pub fn for_plane(
        layout: SampleLayout,
        plane_index: u8,
        width: u32,
        height: u32,
    ) -> Result<Self, FrequencyError> {
        let (components, color, lossless_components, planar_chroma) = match (layout, plane_index) {
            (SampleLayout::I8 | SampleLayout::A8, 0) => (1, ColorTransform::None, 1, false),
            (SampleLayout::L8, 0) => (1, ColorTransform::None, 0, false),
            (SampleLayout::RGB888, 0) => (3, ColorTransform::Rgb, 0, false),
            (SampleLayout::RGBA8888, 0) => (4, ColorTransform::Rgb, 1 << 3, false),
            (SampleLayout::BGRA8888, 0) => (4, ColorTransform::Bgr, 1 << 3, false),
            (SampleLayout::I420 | SampleLayout::YV12, 0) => (1, ColorTransform::None, 0, false),
            (SampleLayout::I420 | SampleLayout::YV12, 1 | 2) => (1, ColorTransform::None, 0, true),
            (SampleLayout::NV12 | SampleLayout::NV21, 0) => (1, ColorTransform::None, 0, false),
            (SampleLayout::NV12 | SampleLayout::NV21, 1) => (2, ColorTransform::None, 0, true),
            _ => {
                return Err(FrequencyError::UnsupportedLayout {
                    layout,
                    plane_index,
                });
            }
        };
        let geometry = Self {
            layout,
            plane_index,
            width,
            height,
            components,
            color,
            lossless_components,
            planar_chroma,
        };
        geometry.decoded_len()?;
        Ok(geometry)
    }

    /// 返回所属的样本布局。
    ///
    /// # 返回值
    /// 返回构造该几何时传入的 `SampleLayout`。
    pub const fn layout(self) -> SampleLayout {
        self.layout
    }

    /// 返回在布局中的平面索引。
    ///
    /// # 返回值
    /// 返回构造时传入的平面索引。
    pub const fn plane_index(self) -> u8 {
        self.plane_index
    }

    /// 返回平面宽度（像素或采样单元）。
    ///
    /// # 返回值
    /// 返回构造时传入的宽度。
    pub const fn width(self) -> u32 {
        self.width
    }

    /// 返回平面高度（像素或采样单元）。
    ///
    /// # 返回值
    /// 返回构造时传入的高度。
    pub const fn height(self) -> u32 {
        self.height
    }

    /// 返回每个位置的分量数。
    ///
    /// # 返回值
    /// 返回由布局与平面索引决定的 `1..=4` 分量数。
    pub const fn components(self) -> u8 {
        self.components
    }

    /// 计算解码后的字节数。
    ///
    /// # 返回值
    /// 返回 `width * height * components`。
    ///
    /// # 错误
    /// 结果超出 `usize` 范围时返回 `FrequencyError::SizeOverflow`。
    pub fn decoded_len(self) -> Result<usize, FrequencyError> {
        usize::try_from(u64::from(self.width) * u64::from(self.height))
            .ok()
            .and_then(|samples| samples.checked_mul(usize::from(self.components)))
            .ok_or(FrequencyError::SizeOverflow)
    }

    /// 计算所有块与分量的系数总数。
    ///
    /// # 返回值
    /// 返回块数量乘以分量数再乘以每块系数数量后的结果。
    ///
    /// # 错误
    /// 任一乘法溢出或结果无法放入 `usize` 时返回
    /// `FrequencyError::SizeOverflow`。
    pub(crate) fn coefficient_count(self) -> Result<usize, FrequencyError> {
        let blocks = u64::from(self.width.div_ceil(BLOCK as u32))
            .checked_mul(u64::from(self.height.div_ceil(BLOCK as u32)))
            .and_then(|count| count.checked_mul(u64::from(self.components)))
            .and_then(|count| count.checked_mul(COEFFICIENTS as u64))
            .ok_or(FrequencyError::SizeOverflow)?;
        usize::try_from(blocks).map_err(|_| FrequencyError::SizeOverflow)
    }

    /// 判断给定分量是否为色度分量。
    ///
    /// # 参数
    /// - `component`: 分量索引。
    ///
    /// # 返回值
    /// 平面色度布局或 RGB/BGR 布局中索引为 1 或 2 的分量返回 `true`。
    fn is_chroma_component(self, component: u8) -> bool {
        self.planar_chroma || self.color != ColorTransform::None && matches!(component, 1 | 2)
    }

    /// 将指定块与分量的样本加载为 `BLOCK × BLOCK` 整数数组，越界处复制边缘值。
    ///
    /// # 参数
    /// - `samples`: 紧密排列的平面样本。
    /// - `block_x`: 块的横向索引。
    /// - `block_y`: 块的纵向索引。
    /// - `component`: 分量索引。
    /// - `values`: 接收 `BLOCK * BLOCK` 个变换输入值的数组。
    fn load_component(
        self,
        samples: &[u8],
        block_x: u32,
        block_y: u32,
        component: u8,
        values: &mut [i64; COEFFICIENTS],
    ) {
        for y in 0..BLOCK {
            let sample_y = (block_y * BLOCK as u32 + y as u32).min(self.height - 1);
            for x in 0..BLOCK {
                let sample_x = (block_x * BLOCK as u32 + x as u32).min(self.width - 1);
                let pixel = (sample_y as usize * self.width as usize + sample_x as usize)
                    * usize::from(self.components);
                values[y * BLOCK + x] = self.load_sample(samples, pixel, component);
            }
        }
    }

    /// 读取单个分量样本并转换为变换域的整数表示。
    ///
    /// # 参数
    /// - `samples`: 紧密排列的平面样本。
    /// - `pixel`: 样本位置起始索引。
    /// - `component`: 分量索引。
    ///
    /// # 返回值
    /// 返回以 128 为中心的有符号样本值或对应的颜色变换分量。
    fn load_sample(self, samples: &[u8], pixel: usize, component: u8) -> i64 {
        match self.color {
            ColorTransform::None => i64::from(samples[pixel + usize::from(component)]) - 128,
            ColorTransform::Rgb | ColorTransform::Bgr => {
                let (r, g, b) = match self.color {
                    ColorTransform::Rgb => (
                        i64::from(samples[pixel]),
                        i64::from(samples[pixel + 1]),
                        i64::from(samples[pixel + 2]),
                    ),
                    ColorTransform::Bgr => (
                        i64::from(samples[pixel + 2]),
                        i64::from(samples[pixel + 1]),
                        i64::from(samples[pixel]),
                    ),
                    ColorTransform::None => unreachable!(),
                };
                let co = r - b;
                let temporary = b + (co >> 1);
                let cg = g - temporary;
                let y = temporary + (cg >> 1);
                match component {
                    0 => y - 128,
                    1 => co,
                    2 => cg,
                    _ => i64::from(samples[pixel + usize::from(component)]) - 128,
                }
            }
        }
    }

    /// 将重建后的块样本写回输出平面，越界部分跳过。
    ///
    /// # 参数
    /// - `components`: 所有分量的系数块。
    /// - `block_x`: 块的横向索引。
    /// - `block_y`: 块的纵向索引。
    /// - `reversible`: 是否使用精确重建校验。
    /// - `output`: 可选的输出平面；为 `None` 时只校验不写出。
    ///
    /// # 错误
    /// 精确重建值超出字节范围时返回
    /// `FrequencyError::ReconstructedOutOfRange`。
    fn store_block(
        self,
        components: &[[i64; COEFFICIENTS]; MAX_COMPONENTS],
        block_x: u32,
        block_y: u32,
        reversible: bool,
        mut output: Option<&mut [u8]>,
    ) -> Result<(), FrequencyError> {
        for y in 0..BLOCK {
            let sample_y = block_y * BLOCK as u32 + y as u32;
            if sample_y >= self.height {
                continue;
            }
            for x in 0..BLOCK {
                let sample_x = block_x * BLOCK as u32 + x as u32;
                if sample_x >= self.width {
                    continue;
                }
                let index = y * BLOCK + x;
                let pixel = (sample_y as usize * self.width as usize + sample_x as usize)
                    * usize::from(self.components);
                let mut bytes = [0u8; MAX_COMPONENTS];
                self.reconstruct_pixel(components, index, reversible, &mut bytes)?;
                if let Some(output) = output.as_deref_mut() {
                    let len = usize::from(self.components);
                    output[pixel..pixel + len].copy_from_slice(&bytes[..len]);
                }
            }
        }
        Ok(())
    }

    /// 由块系数重建单个像素的字节值。
    ///
    /// # 参数
    /// - `components`: 所有分量的系数块。
    /// - `index`: 块内像素索引。
    /// - `reversible`: 是否对颜色分量使用精确重建校验。
    /// - `output`: 接收重建字节的缓冲区。
    ///
    /// # 错误
    /// 精确重建值超出字节范围时返回
    /// `FrequencyError::ReconstructedOutOfRange`。
    fn reconstruct_pixel(
        self,
        components: &[[i64; COEFFICIENTS]; MAX_COMPONENTS],
        index: usize,
        reversible: bool,
        output: &mut [u8; MAX_COMPONENTS],
    ) -> Result<(), FrequencyError> {
        match self.color {
            ColorTransform::None => {
                for component in 0..self.components {
                    output[usize::from(component)] = reconstructed_byte(
                        components[usize::from(component)][index] + 128,
                        reversible || self.lossless_components & (1 << component) != 0,
                    )?;
                }
            }
            ColorTransform::Rgb | ColorTransform::Bgr => {
                let y = components[0][index] + 128;
                let co = components[1][index];
                let cg = components[2][index];
                let temporary = y - (cg >> 1);
                let g = cg + temporary;
                let b = temporary - (co >> 1);
                let r = b + co;
                let exact = reversible;
                let r = reconstructed_byte(r, exact)?;
                let g = reconstructed_byte(g, exact)?;
                let b = reconstructed_byte(b, exact)?;
                match self.color {
                    ColorTransform::Rgb => output[..3].copy_from_slice(&[r, g, b]),
                    ColorTransform::Bgr => output[..3].copy_from_slice(&[b, g, r]),
                    ColorTransform::None => unreachable!(),
                }
                if self.components == 4 {
                    output[3] = reconstructed_byte(components[3][index] + 128, true)?;
                }
            }
        }
        Ok(())
    }
}

/// 已验证的精确频率流与紧致输出要求。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrequencyDecodePlan<'a> {
    codec: Frequency,
    geometry: FrequencyGeometry,
    input: &'a [u8],
}

impl<'a> FrequencyDecodePlan<'a> {
    /// 返回解码使用的频率配置。
    ///
    /// # 返回值
    /// 返回生成该计划的 `Frequency`。
    pub const fn codec(self) -> Frequency {
        self.codec
    }

    /// 返回平面的几何信息。
    ///
    /// # 返回值
    /// 返回生成该计划时校验通过的 `FrequencyGeometry`。
    pub const fn geometry(self) -> FrequencyGeometry {
        self.geometry
    }

    /// 返回已验证的编码输入切片。
    ///
    /// # 返回值
    /// 返回该计划借用的编码字节。
    pub const fn input(self) -> &'a [u8] {
        self.input
    }

    /// 返回解码后的精确字节数。
    ///
    /// # 返回值
    /// 返回该几何对应的样本字节数。
    ///
    /// # Panic
    /// 若几何的 `decoded_len` 计算溢出则触发 `expect` panic，但已验证的计划不会
    /// 出现这种情况。
    pub fn decoded_len(self) -> usize {
        self.geometry
            .decoded_len()
            .expect("validated frequency geometry")
    }

    /// 将已验证的块回放到紧致的调用方存储中。
    pub fn decode_into(self, output: &mut [u8]) -> Result<usize, FrequencyError> {
        let needed = self.decoded_len();
        if output.len() < needed {
            return Err(FrequencyError::OutputTooSmall {
                needed,
                available: output.len(),
            });
        }
        let mut cursor = Cursor::new(self.input);
        self.codec
            .replay(self.geometry, &mut cursor, Some(&mut output[..needed]))?;
        debug_assert!(cursor.is_empty());
        Ok(needed)
    }
}

/// 将一组系数按零游程与非零值字节编码后发射。
///
/// # 参数
/// - `coefficients`: 待编码的系数数组。
/// - `emitter`: 目标字节发射器。
///
/// # 错误
/// 系数超出 `i32` 范围时返回 `FrequencyError::CoefficientOverflow`；
/// 发射器写入失败时返回对应错误。
fn emit_coefficients(
    coefficients: &[i64; COEFFICIENTS],
    emitter: &mut Emitter<'_>,
) -> Result<(), FrequencyError> {
    let mut index = 0;
    while index < COEFFICIENTS {
        if coefficients[index] == 0 {
            let start = index;
            while index < COEFFICIENTS && coefficients[index] == 0 && index - start < 128 {
                index += 1;
            }
            emitter.put(&[(index - start - 1) as u8])?;
            continue;
        }
        let start = index;
        while index < COEFFICIENTS && coefficients[index] != 0 && index - start < 128 {
            index += 1;
        }
        emitter.put(&[0x80 | (index - start - 1) as u8])?;
        for coefficient in &coefficients[start..index] {
            let value =
                i32::try_from(*coefficient).map_err(|_| FrequencyError::CoefficientOverflow)?;
            emit_varint(zigzag(value), emitter)?;
        }
    }
    Ok(())
}

/// 从游标读取一组系数，并校验游程长度与字面量非零约束。
///
/// # 参数
/// - `cursor`: 系数流游标。
/// - `coefficients`: 接收解码系数的数组。
///
/// # 错误
/// 输入截断、游程越界、非零块含零值、变长整数溢出或非规范编码时返回
/// `FrequencyError`。
fn read_coefficients(
    cursor: &mut Cursor<'_>,
    coefficients: &mut [i64; COEFFICIENTS],
) -> Result<(), FrequencyError> {
    let mut index = 0;
    while index < COEFFICIENTS {
        let op = cursor.byte()?;
        let count = usize::from(op & 0x7f) + 1;
        let end = index
            .checked_add(count)
            .filter(|end| *end <= COEFFICIENTS)
            .ok_or(FrequencyError::CoefficientRunOverflow {
                remaining: COEFFICIENTS - index,
                count,
            })?;
        if op & 0x80 == 0 {
            coefficients[index..end].fill(0);
        } else {
            for coefficient in &mut coefficients[index..end] {
                let value = unzigzag(read_varint(cursor)?) as i64;
                if value == 0 {
                    return Err(FrequencyError::LiteralZero);
                }
                *coefficient = value;
            }
        }
        index = end;
    }
    Ok(())
}

/// 以无符号 7 位变长整数格式发射一个 `u32`。
///
/// # 参数
/// - `value`: 待编码的非负整数。
/// - `emitter`: 目标字节发射器。
///
/// # 错误
/// 发射器写入失败时返回 `BufferError`。
fn emit_varint(mut value: u32, emitter: &mut Emitter<'_>) -> Result<(), BufferError> {
    let mut bytes = [0u8; 5];
    let mut len = 0;
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        bytes[len] = byte;
        len += 1;
        if value == 0 {
            return emitter.put(&bytes[..len]);
        }
    }
}

/// 读取一个 `u32` 变长整数，并拒绝溢出与非规范编码。
///
/// # 参数
/// - `cursor`: 输入游标。
///
/// # 返回值
/// 返回解码得到的 `u32` 值。
///
/// # 错误
/// 输入截断时返回 `FrequencyError::Truncated`；第五字节超出 4 位或缺少
/// 终止字节时返回 `FrequencyError::VarintOverflow`；多字节编码末字节为零时
/// 返回 `FrequencyError::NonCanonicalVarint`。
fn read_varint(cursor: &mut Cursor<'_>) -> Result<u32, FrequencyError> {
    let mut value = 0u32;
    for index in 0..5 {
        let byte = cursor.byte()?;
        let payload = u32::from(byte & 0x7f);
        if index == 4 && payload > 0x0f {
            return Err(FrequencyError::VarintOverflow);
        }
        value |= payload << (index * 7);
        if byte & 0x80 == 0 {
            if index != 0 && payload == 0 {
                return Err(FrequencyError::NonCanonicalVarint);
            }
            return Ok(value);
        }
    }
    Err(FrequencyError::VarintOverflow)
}

/// 将有符号 32 位整数映射为无符号 ZigZag 编码。
///
/// # 参数
/// - `value`: 待映射的有符号整数。
///
/// # 返回值
/// 返回 ZigZag 编码后的无符号整数。
const fn zigzag(value: i32) -> u32 {
    ((value as u32) << 1) ^ ((value >> 31) as u32)
}

/// 将 ZigZag 编码还原为有符号 32 位整数。
///
/// # 参数
/// - `value`: ZigZag 编码后的无符号整数。
///
/// # 返回值
/// 返回还原后的有符号整数。
const fn unzigzag(value: u32) -> i32 {
    ((value >> 1) as i32) ^ -((value & 1) as i32)
}

/// 对 `BLOCK × BLOCK` 系数执行二维正向提升变换。
///
/// # 参数
/// - `values`: 按行主序排列的系数数组，会被原地更新。
fn forward_2d(values: &mut [i64; COEFFICIENTS]) {
    for row in values.chunks_exact_mut(BLOCK) {
        let row: &mut [i64; BLOCK] = row.try_into().expect("eight-wide row");
        forward_1d(row);
    }
    for x in 0..BLOCK {
        let mut column = [0i64; BLOCK];
        for y in 0..BLOCK {
            column[y] = values[y * BLOCK + x];
        }
        forward_1d(&mut column);
        for y in 0..BLOCK {
            values[y * BLOCK + x] = column[y];
        }
    }
}

/// 对 `BLOCK × BLOCK` 系数执行二维逆向提升变换。
///
/// # 参数
/// - `values`: 按行主序排列的系数数组，会被原地更新。
fn inverse_2d(values: &mut [i64; COEFFICIENTS]) {
    for x in 0..BLOCK {
        let mut column = [0i64; BLOCK];
        for y in 0..BLOCK {
            column[y] = values[y * BLOCK + x];
        }
        inverse_1d(&mut column);
        for y in 0..BLOCK {
            values[y * BLOCK + x] = column[y];
        }
    }
    for row in values.chunks_exact_mut(BLOCK) {
        let row: &mut [i64; BLOCK] = row.try_into().expect("eight-wide row");
        inverse_1d(row);
    }
}

/// 对一行系数执行一维正向提升变换。
///
/// # 参数
/// - `values`: 长度为 `BLOCK` 的一维系数数组，会被原地更新。
fn forward_1d(values: &mut [i64; BLOCK]) {
    let mut active = BLOCK;
    let mut temporary = [0i64; BLOCK];
    while active > 1 {
        let half = active / 2;
        for index in 0..half {
            let a = values[index * 2];
            let b = values[index * 2 + 1];
            let high = a - b;
            temporary[index] = b + (high >> 1);
            temporary[half + index] = high;
        }
        values[..active].copy_from_slice(&temporary[..active]);
        active = half;
    }
}

/// 对一行系数执行一维逆向提升变换。
///
/// # 参数
/// - `values`: 长度为 `BLOCK` 的一维系数数组，会被原地更新。
fn inverse_1d(values: &mut [i64; BLOCK]) {
    let mut active = 2;
    let mut temporary = [0i64; BLOCK];
    while active <= BLOCK {
        let half = active / 2;
        for index in 0..half {
            let low = values[index];
            let high = values[half + index];
            let b = low - (high >> 1);
            temporary[index * 2] = high + b;
            temporary[index * 2 + 1] = b;
        }
        values[..active].copy_from_slice(&temporary[..active]);
        active *= 2;
    }
}

/// 将重建值收窄为字节。
///
/// # 参数
/// - `value`: 重建出的整数值。
/// - `exact`: 为 `true` 时要求值必须位于 `0..=255`，否则钳制。
///
/// # 返回值
/// 返回收窄后的字节。
///
/// # 错误
/// `exact` 为 `true` 且 `value` 超出 `u8` 范围时返回
/// `FrequencyError::ReconstructedOutOfRange`。
fn reconstructed_byte(value: i64, exact: bool) -> Result<u8, FrequencyError> {
    if exact {
        u8::try_from(value).map_err(|_| FrequencyError::ReconstructedOutOfRange(value))
    } else {
        Ok(value.clamp(0, 255) as u8)
    }
}

/// 无效的配置、几何、系数流或调用方存储。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FrequencyError {
    UnexpectedCoding(CodingId),
    UnsupportedRevision {
        coding: CodingId,
        revision: u16,
    },
    UnexpectedParameters(CodingId),
    InvalidQuality(u8),
    UnsupportedLayout {
        layout: SampleLayout,
        plane_index: u8,
    },
    SizeOverflow,
    SampleLengthMismatch {
        expected: usize,
        actual: usize,
    },
    OutputTooSmall {
        needed: usize,
        available: usize,
    },
    Truncated {
        offset: usize,
    },
    CoefficientRunOverflow {
        remaining: usize,
        count: usize,
    },
    LiteralZero,
    NonCanonicalVarint,
    VarintOverflow,
    CoefficientOverflow,
    ReconstructedOutOfRange(i64),
    TrailingData {
        offset: usize,
    },
}

impl From<BufferError> for FrequencyError {
    /// 将缓冲区错误转换为频率编码错误。
    ///
    /// # 参数
    /// - `error`: 待转换的缓冲区错误。
    ///
    /// # 返回值
    /// 返回对应的 `FrequencyError` 变体。
    fn from(error: BufferError) -> Self {
        match error {
            BufferError::SizeOverflow => Self::SizeOverflow,
            BufferError::Truncated { offset } => Self::Truncated { offset },
        }
    }
}
