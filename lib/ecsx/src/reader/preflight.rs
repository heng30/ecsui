use super::{ChunkRef, ContainerHeader, PayloadLimits, Reader};
use crate::ChunkType;
use crate::font::{FontError, FontView};
use crate::frames::FramesError;
use crate::image::{ImageReadError, ImageRef};
use crate::meta::MetaDecodeError;
use crate::palette::PaletteDecodeError;
use crate::reader::ReadError;
use crate::scene::{Scene, VectorReadError};

/// 负载校验结果在源文件中的位置。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PayloadLocation {
    Chunk {
        index: u16,
        chunk_type: ChunkType,
        payload_offset: u32,
    },
}

/// 有界负载校验报告的语义失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PayloadValidationFailure {
    UnsupportedStandardPayload,
    Image(ImageReadError),
    Font(FontError),
    Vector(VectorReadError),
    Meta(MetaDecodeError),
    Palette(PaletteDecodeError),
    Frames(FramesError),
    Module(crate::module::ModuleReadError),
}

/// 与 MIRX 源文件位置绑定的负载校验失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PayloadValidationError {
    location: PayloadLocation,
    failure: PayloadValidationFailure,
}

impl PayloadValidationError {
    /// 返回失败所在的源文件位置。
    pub const fn location(&self) -> PayloadLocation {
        self.location
    }

    /// 返回具体的校验失败原因。
    pub const fn failure(&self) -> PayloadValidationFailure {
        self.failure
    }

    /// 将失败原因绑定到指定分块的位置。
    ///
    /// # 参数
    /// - `chunk`: 出错的分块引用
    /// - `failure`: 校验失败原因
    ///
    /// # 返回值
    /// 带分块位置信息的校验失败。
    ///
    /// # Panic
    /// 当已验证的分块索引无法用 `u16` 表示时 panic。
    fn at_chunk(chunk: ChunkRef<'_>, failure: PayloadValidationFailure) -> Self {
        Self {
            location: PayloadLocation::Chunk {
                index: u16::try_from(chunk.index()).expect("validated MIRX chunk count"),
                chunk_type: chunk.chunk_type(),
                payload_offset: chunk.payload_offset(),
            },
            failure,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PreflightStatus {
    Validated,
    UnsupportedStandard,
    Custom,
}

impl<'a> Reader<'a> {
    /// 零分配地校验每个已实现的标准负载。
    ///
    /// 自定义分块类型会被跳过。未实现预检的标准类型会被显式报告，而不是视为合法。
    pub fn validate_known_payloads(
        &self,
        limits: &PayloadLimits,
    ) -> Result<(), PayloadValidationError> {
        if matches!(self.header, ContainerHeader::Flat(_)) {
            return Ok(());
        }

        for chunk in self.chunks() {
            match preflight_chunk(chunk, limits) {
                Ok(PreflightStatus::Validated | PreflightStatus::Custom) => {}
                Ok(PreflightStatus::UnsupportedStandard) => {
                    return Err(PayloadValidationError::at_chunk(
                        chunk,
                        PayloadValidationFailure::UnsupportedStandardPayload,
                    ));
                }
                Err(failure) => {
                    return Err(PayloadValidationError::at_chunk(chunk, failure));
                }
            }
        }
        Ok(())
    }

    /// 校验所有关键分块的负载是否符合要求。
    ///
    /// # 参数
    /// - `limits`: 负载预检上限
    ///
    /// # 返回值
    /// 所有关键分块均被理解且合法时返回 `Ok(())`。
    ///
    /// # 错误
    /// 关键分块类型未知、标准类型未实现预检或负载校验失败时返回对应 `ReadError`。
    pub(super) fn validate_critical_payloads(
        &self,
        limits: &PayloadLimits,
    ) -> Result<(), ReadError> {
        for chunk in self.chunks().filter(|chunk| chunk.flags().is_critical()) {
            require_understood_critical(chunk, preflight_chunk(chunk, limits))?;
        }
        Ok(())
    }
}

/// 将关键分块的预检结果转换为读取器要求的结果。
///
/// # 参数
/// - `chunk`: 关键分块引用
/// - `preflight`: 该分块的预检结果
///
/// # 返回值
/// 预检通过时返回 `Ok(())`。
///
/// # 错误
/// 未实现标准预检或校验失败时返回 `CriticalPayload`，自定义类型时返回 `UnknownCriticalChunk`。
///
/// # Panic
/// 当已验证的分块索引无法用 `u16` 表示时 panic。
pub(crate) fn require_understood_critical(
    chunk: ChunkRef<'_>,
    preflight: Result<PreflightStatus, PayloadValidationFailure>,
) -> Result<(), ReadError> {
    match preflight {
        Ok(PreflightStatus::Validated) => Ok(()),
        Ok(PreflightStatus::UnsupportedStandard) => Err(ReadError::CriticalPayload(
            PayloadValidationError::at_chunk(
                chunk,
                PayloadValidationFailure::UnsupportedStandardPayload,
            ),
        )),
        Ok(PreflightStatus::Custom) => Err(ReadError::UnknownCriticalChunk {
            index: u16::try_from(chunk.index()).expect("validated MIRX chunk count"),
            chunk_type: chunk.chunk_type(),
            payload_offset: chunk.payload_offset(),
        }),
        Err(failure) => Err(ReadError::CriticalPayload(
            PayloadValidationError::at_chunk(chunk, failure),
        )),
    }
}

/// 对单个分块执行有界预检并返回其状态。
///
/// # 参数
/// - `chunk`: 待检查分块引用
/// - `limits`: 负载预检上限
///
/// # 返回值
/// 已校验、标准类型未实现预检或自定义类型三种状态之一。
///
/// # 错误
/// 对应标准负载的解析、结构或资源上限校验失败时返回具体失败原因。
///
/// # Panic
/// 当已识别的 `FRAMES` 或 `MODULE` 分块未返回类型化视图时 panic。
pub(crate) fn preflight_chunk(
    chunk: ChunkRef<'_>,
    limits: &PayloadLimits,
) -> Result<PreflightStatus, PayloadValidationFailure> {
    match chunk.chunk_type() {
        ChunkType::IMAGE => {
            if let Some(ImageRef::Encoded(image)) =
                chunk.image().map_err(PayloadValidationFailure::Image)?
            {
                image.preflight(limits).map_err(|error| {
                    PayloadValidationFailure::Image(ImageReadError::Encoded(error))
                })?;
            }
            Ok(PreflightStatus::Validated)
        }
        ChunkType::FONT => {
            FontView::open_at(chunk.payload(), chunk.payload_offset(), limits)
                .and_then(|font| font.preflight(limits))
                .map_err(PayloadValidationFailure::Font)?;
            Ok(PreflightStatus::Validated)
        }
        ChunkType::VECTOR => {
            Scene::preflight(chunk.payload(), limits).map_err(PayloadValidationFailure::Vector)?;
            Ok(PreflightStatus::Validated)
        }
        ChunkType::META => {
            chunk.meta(limits).map_err(PayloadValidationFailure::Meta)?;
            Ok(PreflightStatus::Validated)
        }
        ChunkType::PALETTE => {
            chunk
                .palette(limits)
                .map_err(PayloadValidationFailure::Palette)?;
            Ok(PreflightStatus::Validated)
        }
        ChunkType::FRAMES => {
            let frames = chunk
                .frames(limits)
                .map_err(PayloadValidationFailure::Frames)?
                .expect("FRAMES chunk must return a typed view");
            frames
                .validate_data()
                .map_err(PayloadValidationFailure::Frames)?;
            Ok(PreflightStatus::Validated)
        }
        ChunkType::MODULE => {
            chunk
                .module()
                .map_err(PayloadValidationFailure::Module)?
                .expect("MODULE chunk must return a typed view");
            Ok(PreflightStatus::Validated)
        }
        chunk_type if is_standard(chunk_type) => Ok(PreflightStatus::UnsupportedStandard),
        _ => Ok(PreflightStatus::Custom),
    }
}

/// 判断分块类型是否属于当前已定义的标准类型。
const fn is_standard(chunk_type: ChunkType) -> bool {
    matches!(
        chunk_type,
        ChunkType::IMAGE
            | ChunkType::FRAMES
            | ChunkType::VECTOR
            | ChunkType::FONT
            | ChunkType::MODULE
            | ChunkType::META
            | ChunkType::PALETTE
    )
}

#[cfg(test)]
#[path = "../../tests/unit/reader/preflight/tests.rs"]
mod tests;
