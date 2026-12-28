use super::{DecodeUnitRef, UnitMemoryPlan, output::UnitOutput};
use crate::{
    coding::{
        CodingId, FrameDelta, FrameDeltaDecodePlan, FrameDeltaError, Frequency, FrequencyError,
        FrequencyGeometry, Lz4, Lz4DecodePlan, Lz4Error, Pixel, PixelDecodePlan, PixelError, Rle,
        RleDecodePlan, RleError,
    },
    image::{
        BufferRequirementError, ReferenceMode, SampleLayout, SurfaceCopyError, SurfacePlanError,
        SurfacePlane, SurfaceRequirements, SurfaceView,
    },
    media::CodingRecord,
};

#[cfg(test)]
mod frame_delta_tests;
#[cfg(test)]
mod frequency_tests;
#[cfg(test)]
mod lz4_tests;
#[cfg(test)]
mod raw_tests;
#[cfg(test)]
mod tests;

/// 校验后的标量执行计划，输出到独立的、调用方拥有的单元存储。
///
/// PIXEL 支持 RGB888/RGBA8888；RAW/RLE/LZ4 与 frequency profile 覆盖选中的紧凑平面行。
/// 组参考模式决定解码样本如何合成到帧中；它不改变这些替换型编解码器。
/// 其他编码 profile 会在规划阶段被拒绝。媒体完整性是另一道独立的闸门，
/// 例如 `ImageGroups::validate_unit`。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitDecodePlan<'a> {
    memory: UnitMemoryPlan,
    decoder: Decoder<'a>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Decoder<'a> {
    Raw(&'a [u8]),
    Pixel(PixelDecodePlan<'a>),
    Rle(RleDecodePlan<'a>),
    Lz4(Lz4DecodePlan<'a>),
    Frequency(FrequencyUnitDecodePlan<'a>),
    FrameDelta(FrameDeltaDecodePlan<'a>),
}

#[derive(Clone, Copy)]
pub(crate) enum ScalarProfile {
    Raw,
    Pixel(Pixel),
    Rle(Rle),
    Lz4(Lz4),
    Frequency(Frequency),
    FrameDelta(FrameDelta),
}

impl ScalarProfile {
    /// 根据单元记录的编码信息与表面采样布局构造标量 profile。
    ///
    /// # 参数
    /// - `unit`: 待解码单元引用。
    ///
    /// # 返回值
    /// 成功时返回对应 `ScalarProfile`。
    ///
    /// # 错误
    /// 编码不受支持、修订不符或参数不合法时返回 `UnitDecodeError`。
    pub(crate) fn for_unit(unit: DecodeUnitRef<'_>) -> Result<Self, UnitDecodeError> {
        Self::new(unit.coding, unit.surface.sample_layout())
    }

    /// 按编码标识与采样布局解析标量 profile。
    ///
    /// # 参数
    /// - `coding`: 编码记录。
    /// - `layout`: 表面采样布局。
    ///
    /// # 返回值
    /// 成功时返回对应的 `ScalarProfile`。
    ///
    /// # 错误
    /// 编码标识不受支持、修订不符、参数非法或 profile 解析失败时返回 `UnitDecodeError`。
    pub(crate) fn new(
        coding: CodingRecord<'_>,
        layout: SampleLayout,
    ) -> Result<Self, UnitDecodeError> {
        match coding.id() {
            CodingId::RAW => {
                if coding.revision() != CodingRecord::RAW.revision() {
                    return Err(UnitDecodeError::UnsupportedRevision {
                        coding: coding.id(),
                        revision: coding.revision(),
                    });
                }
                if !coding.params().is_empty() {
                    return Err(UnitDecodeError::UnexpectedParameters(coding.id()));
                }
                Ok(Self::Raw)
            }
            CodingId::PIXEL => Pixel::from_record(coding, layout)
                .map(Self::Pixel)
                .map_err(UnitDecodeError::Pixel),
            CodingId::RLE => Rle::from_record(coding)
                .map(Self::Rle)
                .map_err(UnitDecodeError::Rle),
            CodingId::LZ4 => Lz4::from_record(coding)
                .map(Self::Lz4)
                .map_err(UnitDecodeError::Lz4),
            CodingId::FREQUENCY_REVERSIBLE | CodingId::FREQUENCY_QUANTIZED => {
                Frequency::from_record(coding)
                    .map(Self::Frequency)
                    .map_err(UnitDecodeError::Frequency)
            }
            CodingId::FRAME_DELTA => FrameDelta::from_record(coding)
                .map(Self::FrameDelta)
                .map_err(UnitDecodeError::FrameDelta),
            id => Err(UnitDecodeError::UnsupportedCoding(id)),
        }
    }

    /// 为给定输入数据与内存规划构建完整的解码计划。
    ///
    /// # 参数
    /// - `data`: 编码后的输入字节。
    /// - `memory`: 输出内存规划。
    ///
    /// # 返回值
    /// 成功时返回 `UnitDecodePlan`。
    ///
    /// # 错误
    /// 长度不符、几何溢出或 profile 规划失败时返回 `UnitDecodeError`。
    pub(crate) fn plan(
        self,
        data: &[u8],
        memory: UnitMemoryPlan,
    ) -> Result<UnitDecodePlan<'_>, UnitDecodeError> {
        let decoder = match self {
            Self::Raw => {
                let expected = memory.sample_byte_len();
                if data.len() != expected {
                    return Err(UnitDecodeError::SampleLengthMismatch {
                        expected,
                        actual: data.len(),
                    });
                }
                Decoder::Raw(data)
            }
            Self::Pixel(codec) => {
                let geometry = memory.plane(0).expect("pixel plane").geometry();
                let count =
                    usize::try_from(u64::from(geometry.width()) * u64::from(geometry.height()))
                        .map_err(|_| UnitDecodeError::Memory(SurfacePlanError::SizeOverflow))?;
                Decoder::Pixel(codec.plan(data, count).map_err(UnitDecodeError::Pixel)?)
            }
            Self::Rle(codec) => Decoder::Rle(
                codec
                    .plan(data, memory.sample_byte_len())
                    .map_err(UnitDecodeError::Rle)?,
            ),
            Self::Lz4(codec) => Decoder::Lz4(
                codec
                    .plan(data, memory.sample_byte_len())
                    .map_err(UnitDecodeError::Lz4)?,
            ),
            Self::Frequency(codec) => Decoder::Frequency(
                FrequencyUnitDecodePlan::new(codec, data, memory)
                    .map_err(UnitDecodeError::Frequency)?,
            ),
            Self::FrameDelta(codec) => Decoder::FrameDelta(
                codec
                    .plan(data, memory.sample_byte_len())
                    .map_err(UnitDecodeError::FrameDelta)?,
            ),
        };
        Ok(UnitDecodePlan { memory, decoder })
    }

    /// 估算解码该单元所需的额外工作量。
    ///
    /// # 参数
    /// - `memory`: 输出内存规划。
    ///
    /// # 返回值
    /// 非 frequency profile 返回 `0`；frequency profile 返回系数总数乘以 16。
    ///
    /// # 错误
    /// frequency 几何或系数计数溢出时返回 `UnitDecodeError::Frequency`。
    pub(crate) fn extra_work(self, memory: UnitMemoryPlan) -> Result<u64, UnitDecodeError> {
        let Self::Frequency(_) = self else {
            return Ok(0);
        };
        let mut coefficients = 0u64;
        for plane in memory.planes() {
            let geometry = FrequencyGeometry::for_plane(
                memory.source_surface().sample_layout(),
                plane.index(),
                plane.geometry().width(),
                plane.geometry().height(),
            )
            .map_err(UnitDecodeError::Frequency)?;
            coefficients = coefficients
                .checked_add(
                    geometry
                        .coefficient_count()
                        .map_err(UnitDecodeError::Frequency)? as u64,
                )
                .ok_or(UnitDecodeError::Frequency(FrequencyError::SizeOverflow))?;
        }
        coefficients
            .checked_mul(16)
            .ok_or(UnitDecodeError::Frequency(FrequencyError::SizeOverflow))
    }
}

impl<'a> DecodeUnitRef<'a> {
    /// 校验 profile 语法并规划一个完整的标量解码单元。
    ///
    /// 逻辑输出尺寸来自经检查的局部平面几何。存储字节按字节读取，不要求硬件输入对齐；
    /// 存储中声明的对齐承诺仍可在此单元上单独检查。
    pub fn decode_plan(
        self,
        requirements: SurfaceRequirements,
    ) -> Result<UnitDecodePlan<'a>, UnitDecodeError> {
        let profile = ScalarProfile::for_unit(self)?;
        if matches!(profile, ScalarProfile::FrameDelta(_))
            && self.reference != ReferenceMode::Previous
        {
            return Err(UnitDecodeError::PreviousReferenceRequired(self.coding.id()));
        }
        let memory = self
            .memory_plan(requirements)
            .map_err(UnitDecodeError::Memory)?;
        profile.plan(self.data, memory)
    }
}

impl UnitDecodePlan<'_> {
    /// 返回该计划的内存规划。
    pub const fn memory_plan(self) -> UnitMemoryPlan {
        self.memory
    }

    /// 直接解码到规划好的行中，不使用紧凑暂存缓冲区。
    ///
    /// 写入前会校验实际地址与容量。分配填充会被清零，末尾多余部分保持不变。
    /// 结果只借用输出缓冲区，因此可以比编码输入和本计划存活更久。
    pub fn decode_into(self, output: &mut [u8]) -> Result<DecodedUnit<'_>, UnitDecodeError> {
        if let Decoder::FrameDelta(_) = self.decoder {
            return Err(UnitDecodeError::ReferenceRequired(CodingId::FRAME_DELTA));
        }
        self.memory
            .buffer_requirements()
            .validate(output)
            .map_err(UnitDecodeError::Output)?;
        let output = &mut output[..self.memory.byte_len() as usize];
        if let Decoder::Frequency(plan) = self.decoder {
            plan.decode_tight_into(&mut output[..self.memory.sample_byte_len()])
                .expect("validated frequency unit");
            UnitOutput::expand_tight(self.memory, output);
            return Ok(DecodedUnit {
                memory: self.memory,
                bytes: output,
            });
        }
        let mut writer = UnitOutput::new(self.memory, output);
        match self.decoder {
            Decoder::Raw(bytes) => writer.write(bytes),
            Decoder::Pixel(plan) => {
                let channels = usize::from(
                    self.memory
                        .plane(0)
                        .expect("pixel plane")
                        .geometry()
                        .bits_per_element(),
                ) / 8;
                plan.for_each_run(|value, count| writer.repeat(&value[..channels], count));
            }
            Decoder::Rle(plan) => plan.for_each_block(|bytes, repeat| writer.repeat(bytes, repeat)),
            Decoder::Lz4(plan) => plan.for_each_sequence(|bytes, matched| {
                writer.write(bytes);
                if let Some((distance, len)) = matched {
                    writer.copy_match(distance, len);
                }
            }),
            Decoder::Frequency(_) => unreachable!("handled before sequential output"),
            Decoder::FrameDelta(_) => unreachable!("reference checked before output binding"),
        }
        writer.finish();
        Ok(DecodedUnit {
            memory: self.memory,
            bytes: output,
        })
    }

    /// 从已校验表面重建上一帧残差。
    ///
    /// 参考区域会先复制到紧凑工作区前缀，残差原地应用，
    /// 只有参考缓冲与输出缓冲都通过校验后才会展开物理行填充。
    pub fn decode_from<'output>(
        self,
        reference: SurfaceView<'_>,
        output: &'output mut [u8],
    ) -> Result<DecodedUnit<'output>, UnitDecodeError> {
        let Decoder::FrameDelta(plan) = self.decoder else {
            return Err(UnitDecodeError::ReferenceNotSupported(self.coding_id()));
        };
        self.memory
            .buffer_requirements()
            .validate(output)
            .map_err(UnitDecodeError::Output)?;
        reference
            .copy_unit_tight_into(output, self.memory)
            .map_err(UnitDecodeError::Reference)?;
        plan.apply_into(&mut output[..self.memory.sample_byte_len()])
            .map_err(UnitDecodeError::FrameDelta)?;
        UnitOutput::expand_tight(self.memory, output);
        Ok(DecodedUnit {
            memory: self.memory,
            bytes: &output[..self.memory.byte_len() as usize],
        })
    }

    /// 返回该计划所用解码器对应的编码标识。
    fn coding_id(self) -> CodingId {
        match self.decoder {
            Decoder::Raw(_) => CodingId::RAW,
            Decoder::Pixel(_) => CodingId::PIXEL,
            Decoder::Rle(_) => CodingId::RLE,
            Decoder::Lz4(_) => CodingId::LZ4,
            Decoder::Frequency(plan) => plan.codec.coding_id(),
            Decoder::FrameDelta(_) => CodingId::FRAME_DELTA,
        }
    }
}

/// 借用的已解码单元平面，与编码源的生命周期无关。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DecodedUnit<'a> {
    memory: UnitMemoryPlan,
    bytes: &'a [u8],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FrequencyUnitDecodePlan<'a> {
    codec: Frequency,
    input: &'a [u8],
    memory: UnitMemoryPlan,
}

impl<'a> FrequencyUnitDecodePlan<'a> {
    /// 校验整个输入流与各平面 frequency 前缀，构造平面级解码计划。
    ///
    /// # 参数
    /// - `codec`: frequency 参数。
    /// - `input`: 编码输入流。
    /// - `memory`: 输出内存规划。
    ///
    /// # 返回值
    /// 成功时返回 `FrequencyUnitDecodePlan`。
    ///
    /// # 错误
    /// 平面几何不受支持或输入含尾随数据时返回 `FrequencyError`。
    fn new(
        codec: Frequency,
        input: &'a [u8],
        memory: UnitMemoryPlan,
    ) -> Result<Self, FrequencyError> {
        let mut remaining = input;
        for plane in memory.planes() {
            let geometry = FrequencyGeometry::for_plane(
                memory.source_surface().sample_layout(),
                plane.index(),
                plane.geometry().width(),
                plane.geometry().height(),
            )?;
            let (_, consumed) = codec.plan_prefix(remaining, geometry)?;
            remaining = &remaining[consumed..];
        }
        if !remaining.is_empty() {
            return Err(FrequencyError::TrailingData {
                offset: input.len() - remaining.len(),
            });
        }
        Ok(Self {
            codec,
            input,
            memory,
        })
    }

    /// 将各平面 frequency 数据依次解码到紧凑输出缓冲区。
    ///
    /// # 参数
    /// - `output`: 长度为 `memory.sample_byte_len()` 的紧凑输出缓冲区。
    ///
    /// # 错误
    /// 解析或解码任一平面失败时返回 `FrequencyError`。
    fn decode_tight_into(self, output: &mut [u8]) -> Result<(), FrequencyError> {
        debug_assert_eq!(output.len(), self.memory.sample_byte_len());
        let mut input = self.input;
        let mut output_offset = 0;
        for plane in self.memory.planes() {
            let geometry = FrequencyGeometry::for_plane(
                self.memory.source_surface().sample_layout(),
                plane.index(),
                plane.geometry().width(),
                plane.geometry().height(),
            )?;
            let (plan, consumed) = self.codec.plan_prefix(input, geometry)?;
            let len = plan.decoded_len();
            plan.decode_into(&mut output[output_offset..output_offset + len])?;
            input = &input[consumed..];
            output_offset += len;
        }
        debug_assert!(input.is_empty());
        debug_assert_eq!(output_offset, output.len());
        Ok(())
    }
}
impl<'a> DecodedUnit<'a> {
    /// 返回该解码单元的内存规划。
    pub const fn memory_plan(self) -> UnitMemoryPlan {
        self.memory
    }

    /// 按原始表面平面索引查找平面，并保留其局部几何。
    pub fn plane(self, index: u8) -> Option<SurfacePlane<'a>> {
        let plane = self.memory.plane(index)?;
        Some(SurfacePlane {
            geometry: plane.geometry(),
            memory: plane.memory(),
            bytes: plane
                .memory()
                .bytes(self.bytes)
                .expect("planned decoded plane"),
        })
    }

    /// 返回按平面索引顺序遍历已解码平面的双向迭代器。
    pub fn planes(
        self,
    ) -> impl DoubleEndedIterator<Item = SurfacePlane<'a>> + ExactSizeIterator + core::iter::FusedIterator
    {
        self.memory
            .planes()
            .map(move |plane| self.plane(plane.index()).expect("selected decoded plane"))
    }
}

/// 不支持的单元执行，或非法的语法、内存要求或输出。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum UnitDecodeError {
    UnsupportedCoding(CodingId),
    UnsupportedRevision {
        coding: CodingId,
        revision: u16,
    },
    UnexpectedParameters(CodingId),
    /// 选中平面的紧凑样本字节数与存储的 RAW 单元长度不一致。
    SampleLengthMismatch {
        expected: usize,
        actual: usize,
    },
    Pixel(PixelError),
    Rle(RleError),
    Lz4(Lz4Error),
    Frequency(FrequencyError),
    FrameDelta(FrameDeltaError),
    PreviousReferenceRequired(CodingId),
    ReferenceRequired(CodingId),
    ReferenceNotSupported(CodingId),
    Reference(SurfaceCopyError),
    Memory(SurfacePlanError),
    Output(BufferRequirementError),
}
