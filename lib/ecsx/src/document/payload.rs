use alloc::vec::Vec;

use super::{ChunkNode, Document, DocumentState, EncodeError, FlatRecord, PayloadStorage};
use crate::image::{EncodedImageAsset, EncodedImageView, ImageRef, RawImageView, SurfaceView};
use crate::payload::image::{
    ImageAssetEncodeError, ImagePayloadError, ImagePayloadPlan, ImagePlanes,
};
use crate::{ChunkType, ImageView, PayloadLimits, PrimaryHints};

#[derive(Clone, Copy)]
pub(super) enum PayloadPlacement {
    Fixed(u32),
    Unplaced,
}

pub(super) type ResolvedImagePlanes<'a> = ImagePlanes<'a>;

#[derive(Clone, Copy)]
pub(super) enum ResolvedNodePayload<'a> {
    Contiguous {
        bytes: &'a [u8],
        placement: PayloadPlacement,
    },
    PromotedImage(ResolvedImagePlanes<'a>),
}

impl<'a> ResolvedNodePayload<'a> {
    /// 将解析后的负载打开为帧序列视图。
    ///
    /// # 参数
    /// - `limits`: 打开帧序列时使用的负载上限。
    ///
    /// # 返回值
    /// 连续负载按固定偏移或未放置方式打开为 `FramesView`；提升图像则因尺寸溢出失败。
    ///
    /// # 错误
    /// 负载不是合法帧序列或超出上限时返回 `FramesError`。
    pub(super) fn frames_view(
        self,
        limits: &PayloadLimits,
    ) -> Result<crate::frames::FramesView<'a>, crate::frames::FramesError> {
        match self {
            Self::Contiguous { bytes, placement } => match placement {
                PayloadPlacement::Fixed(offset) => {
                    crate::frames::FramesView::open_at(bytes, offset, limits)
                }
                PayloadPlacement::Unplaced => crate::frames::FramesView::open(bytes, limits),
            },
            Self::PromotedImage(_) => Err(crate::frames::FramesError::SizeOverflow),
        }
    }

    /// 将解析后的负载打开为字体视图。
    ///
    /// # 参数
    /// - `limits`: 打开字体时使用的负载上限。
    ///
    /// # 返回值
    /// 连续负载按固定偏移或未放置方式打开为 `FontView`；提升图像则因尺寸溢出失败。
    ///
    /// # 错误
    /// 负载不是合法字体或超出上限时返回 `FontError`。
    pub(super) fn font_view(
        self,
        limits: &PayloadLimits,
    ) -> Result<crate::font::FontView<'a>, crate::font::FontError> {
        match self {
            Self::Contiguous { bytes, placement } => match placement {
                PayloadPlacement::Fixed(offset) => {
                    crate::font::FontView::open_at(bytes, offset, limits)
                }
                PayloadPlacement::Unplaced => crate::font::FontView::open(bytes, limits),
            },
            Self::PromotedImage(_) => Err(crate::font::FontError::SizeOverflow),
        }
    }
    /// 返回连续负载的原始字节切片；提升图像没有原始连续字节。
    ///
    /// # 返回值
    /// 连续负载返回 `Some`，提升图像返回 `None`。
    pub(super) const fn bytes(self) -> Option<&'a [u8]> {
        match self {
            Self::Contiguous { bytes, .. } => Some(bytes),
            Self::PromotedImage(_) => None,
        }
    }

    /// 计算该负载编码后的字节长度。
    ///
    /// # 返回值
    /// 连续负载直接返回字节长度；提升图像返回其规划负载的编码长度。
    ///
    /// # 错误
    /// 提升图像无法规划负载或尺寸溢出时返回 `EncodeError`。
    pub(super) fn encoded_len(self) -> Result<usize, EncodeError> {
        match self {
            Self::Contiguous { bytes, .. } => Ok(bytes.len()),
            Self::PromotedImage(image) => Ok(plan_image_payload(image)?.encoded_len()),
        }
    }

    /// 将负载编码后复制到调用方提供的缓冲区。
    ///
    /// # 参数
    /// - `out`: 接收负载字节的目标缓冲区。
    ///
    /// # 返回值
    /// 实际写入的字节数。
    ///
    /// # 错误
    /// 缓冲区容量不足返回 `EncodeError::BufferTooSmall`；提升图像规划或编码失败时返回其他 `EncodeError`。
    pub(super) fn copy_into(self, out: &mut [u8]) -> Result<usize, EncodeError> {
        match self {
            Self::Contiguous { bytes, .. } => {
                if out.len() < bytes.len() {
                    return Err(EncodeError::BufferTooSmall {
                        needed: bytes.len(),
                        available: out.len(),
                    });
                }
                out[..bytes.len()].copy_from_slice(bytes);
                Ok(bytes.len())
            }
            Self::PromotedImage(image) => plan_image_payload(image)?
                .copy_payload_into(out)
                .map_err(encode_error_for_image_encoding),
        }
    }

    /// 将负载编码为拥有式字节向量。
    ///
    /// # 返回值
    /// 包含完整负载字节的 `Vec<u8>`。
    ///
    /// # 错误
    /// 分配失败、提升图像规划失败或尺寸溢出时返回 `EncodeError`。
    pub(super) fn to_vec(self) -> Result<Vec<u8>, EncodeError> {
        match self {
            Self::Contiguous { bytes, .. } => {
                let mut out = Vec::new();
                out.try_reserve_exact(bytes.len())
                    .map_err(|_| EncodeError::AllocationFailed)?;
                out.extend_from_slice(bytes);
                Ok(out)
            }
            Self::PromotedImage(image) => plan_image_payload(image)?
                .payload_to_vec()
                .map_err(encode_error_for_image_encoding),
        }
    }

    /// 判断该负载的规范编码字节是否与候选切片一致。
    ///
    /// # 参数
    /// - `candidate`: 用于比较的负载字节。
    ///
    /// # 返回值
    /// 字节完全一致时返回 `true`；提升图像只有在能够规划且与候选一致时才返回 `true`。
    pub(super) fn equals(self, candidate: &[u8]) -> bool {
        match self {
            Self::Contiguous { bytes, .. } => bytes == candidate,
            Self::PromotedImage(image) => {
                plan_image_payload(image).is_ok_and(|plan| plan.equals_payload(candidate))
            }
        }
    }

    /// 校验图像负载契约并推导其主显示提示。
    ///
    /// # 参数
    /// - `limits`: 用于编码图像预检的负载上限。
    ///
    /// # 返回值
    /// 由负载表面推导出的 `PrimaryHints`，包含采样布局、宽高与行步长。
    ///
    /// # 错误
    /// 负载无法解析为图像、主平面缺失或编码图像预检失败时返回 `ImagePayloadError`。
    pub(super) fn validate_image_contract(
        self,
        limits: &PayloadLimits,
    ) -> Result<PrimaryHints, ImagePayloadError> {
        let view = self.image_view()?;
        let stride = match view {
            ImageRef::Raw(raw) => raw
                .plane(0)
                .expect("validated main plane")
                .memory()
                .stride(),
            ImageRef::Encoded(encoded) => {
                encoded
                    .preflight(limits)
                    .map_err(ImagePayloadError::Encoded)?;
                0
            }
        };
        let surface = view.surface();
        Ok(PrimaryHints::new(
            surface.sample_layout(),
            surface.width(),
            surface.height(),
            stride,
        ))
    }

    /// 将负载打开为图像引用视图。
    ///
    /// # 返回值
    /// 连续负载返回按固定偏移或未放置方式打开的 `ImageRef`；提升图像返回由平面规划得到的原始图像引用。
    ///
    /// # 错误
    /// 负载头部或区段无效时返回 `ImagePayloadError`。
    pub(super) fn image_view(self) -> Result<ImageRef<'a>, ImagePayloadError> {
        match self {
            Self::Contiguous { bytes, placement } => match placement {
                PayloadPlacement::Fixed(offset) => ImageRef::open_at(bytes, offset),
                PayloadPlacement::Unplaced => ImageRef::open(bytes),
            }
            .map_err(Into::into),
            Self::PromotedImage(image) => {
                ImagePayloadPlan::from_planes(image).map(|plan| ImageRef::Raw(plan.surface()))
            }
        }
    }

    /// 判断该负载所表示的表面是否与候选表面相等。
    ///
    /// # 参数
    /// - `candidate`: 用于比较的表面视图。
    ///
    /// # 返回值
    /// 负载可解析且其负载字节与候选表面匹配时返回 `true`。
    pub(super) fn equals_surface(self, candidate: SurfaceView<'_>) -> bool {
        match self {
            Self::Contiguous { bytes, placement } => {
                let aligned = match placement {
                    PayloadPlacement::Fixed(_) => self.image_view().is_ok(),
                    PayloadPlacement::Unplaced => true,
                };
                aligned && candidate.matches_payload(bytes).unwrap_or(false)
            }
            Self::PromotedImage(_) => self
                .image_view()
                .is_ok_and(|existing| existing.raw() == Some(candidate)),
        }
    }

    /// 判断该负载是否与给定的编码图像资产等价，并检查其对齐约束。
    ///
    /// # 参数
    /// - `candidate`: 要比较的编码图像资产。
    ///
    /// # 返回值
    /// 负载字节匹配且满足固定偏移对齐要求时返回 `Ok(true)`；提升图像或字节不匹配返回 `Ok(false)`。
    ///
    /// # 错误
    /// 资产负载匹配检查失败时返回 `ImageEncodeError`。
    pub(super) fn equals_encoded(
        self,
        candidate: EncodedImageAsset<'_>,
    ) -> Result<bool, crate::image::ImageEncodeError> {
        let Self::Contiguous { bytes, placement } = self else {
            return Ok(false);
        };
        if !candidate.matches_payload(bytes)? {
            return Ok(false);
        }
        Ok(match placement {
            PayloadPlacement::Unplaced => true,
            PayloadPlacement::Fixed(offset) => EncodedImageView::open(bytes).is_ok_and(|image| {
                image.input_alignment().is_ok_and(|alignment| {
                    image
                        .media()
                        .validate_file_alignment(offset, alignment)
                        .is_ok()
                })
            }),
        })
    }

    /// 将负载解析为紧凑表示的图像平面集合。
    ///
    /// # 返回值
    /// 可表示的图像平面集合 `ResolvedImagePlanes`。
    ///
    /// # 错误
    /// 负载不是紧凑表示的图像或解析失败时返回 `ImagePayloadError`。
    pub(super) fn image_planes(self) -> Result<ResolvedImagePlanes<'a>, ImagePayloadError> {
        let packed = match self {
            Self::Contiguous { bytes, placement } => {
                let raw = match placement {
                    PayloadPlacement::Fixed(offset) => RawImageView::open_at(bytes, offset),
                    PayloadPlacement::Unplaced => RawImageView::open(bytes),
                }
                .map_err(|error| match error {
                    crate::image::RawImageViewError::UnexpectedSection(
                        crate::media::MediaSectionKind::CODINGS,
                    ) => ImagePayloadError::NotRepresentableAsPacked,
                    error => ImagePayloadError::Media(error),
                })?;
                raw.packed()
            }
            Self::PromotedImage(_) => self.image_view()?.raw().and_then(|raw| raw.packed()),
        }
        .ok_or(ImagePayloadError::NotRepresentableAsPacked)?;
        resolved_image_planes(packed)
    }
}

/// 从已解析的图像视图构造平面集合。
///
/// # 参数
/// - `image`: 已解析的图像视图。
///
/// # 返回值
/// 对应的图像平面集合。
///
/// # 错误
/// 视图布局无法表示或尺寸溢出时返回 `ImagePayloadError`。
fn resolved_image_planes(
    image: ImageView<'_>,
) -> Result<ResolvedImagePlanes<'_>, ImagePayloadError> {
    ImagePlanes::from_view(image)
}

/// 从 FLAT 记录解析其图像平面集合。
///
/// # 参数
/// - `document`: 提供源字节与负载上限的文档。
/// - `record`: 描述主图像与附加平面的 FLAT 记录。
///
/// # 返回值
/// 从记录的平面解析出的图像平面集合。
///
/// # 错误
/// 源区段无法解析或平面组合无效时返回 `ImagePayloadError`。
pub(super) fn resolve_flat_record<'document>(
    document: &'document Document<'_>,
    record: &'document FlatRecord<'_>,
) -> Result<ResolvedImagePlanes<'document>, ImagePayloadError> {
    let (main, extra) = record
        .resolve_planes(&document.origin)
        .ok_or(ImagePayloadError::SizeOverflow)?;
    ImagePlanes::new(record.image, main, extra)
}

/// 解析 chunk 节点的负载存储，得到可访问的负载描述。
///
/// # 参数
/// - `document`: 拥有源字节与 FLAT 附件的文档。
/// - `node`: 要解析负载的 chunk 节点。
///
/// # 返回值
/// 连续负载（含固定偏移或未放置）或提升图像负载。
///
/// # 错误
/// 源区段越界或提升 FLAT 记录解析失败时返回 `ImagePayloadError`。
pub(super) fn resolve_node_payload<'document>(
    document: &'document Document<'_>,
    node: &'document ChunkNode<'_>,
) -> Result<ResolvedNodePayload<'document>, ImagePayloadError> {
    match &node.payload {
        PayloadStorage::SourceRange(range) => Ok(ResolvedNodePayload::Contiguous {
            bytes: document
                .origin
                .resolve(*range)
                .ok_or(ImagePayloadError::SizeOverflow)?,
            placement: PayloadPlacement::Fixed(
                u32::try_from(range.start()).map_err(|_| ImagePayloadError::SizeOverflow)?,
            ),
        }),
        PayloadStorage::Borrowed(bytes) => Ok(ResolvedNodePayload::Contiguous {
            bytes,
            placement: PayloadPlacement::Unplaced,
        }),
        PayloadStorage::Owned(bytes) => Ok(ResolvedNodePayload::Contiguous {
            bytes: bytes.as_slice(),
            placement: PayloadPlacement::Unplaced,
        }),
        PayloadStorage::PromotedFlat => {
            let DocumentState::Chunk(chunks) = &document.state else {
                unreachable!("promoted payload requires CHUNK state");
            };
            let record = chunks
                .promoted_flat
                .as_ref()
                .expect("promoted payload tag requires its FLAT sidecar");
            resolve_flat_record(document, record).map(ResolvedNodePayload::PromotedImage)
        }
    }
}

/// 将图像负载错误统一映射为编码错误。
///
/// # 参数
/// - `_`: 被忽略的图像负载错误，统一视为负载无效。
///
/// # 返回值
/// 指向 `ChunkType::IMAGE` 的 `EncodeError::InvalidPayload`。
pub(super) fn encode_error_for_image(_: ImagePayloadError) -> EncodeError {
    EncodeError::InvalidPayload {
        chunk_type: ChunkType::IMAGE,
    }
}

/// 为图像平面集合规划编码负载。
///
/// # 参数
/// - `image`: 要编码的图像平面集合。
///
/// # 返回值
/// 图像负载编码计划 `ImagePayloadPlan`。
///
/// # 错误
/// 尺寸溢出（含表面尺寸溢出）返回 `EncodeError::SizeOverflow`，其他问题返回指向 IMAGE 的 `InvalidPayload`。
fn plan_image_payload(image: ResolvedImagePlanes<'_>) -> Result<ImagePayloadPlan<'_>, EncodeError> {
    ImagePayloadPlan::from_planes(image).map_err(|error| match error {
        ImagePayloadError::SizeOverflow
        | ImagePayloadError::Surface(crate::image::ImageEncodeError::SizeOverflow) => {
            EncodeError::SizeOverflow
        }
        _ => EncodeError::InvalidPayload {
            chunk_type: ChunkType::IMAGE,
        },
    })
}

/// 将图像资产编码错误映射为文档编码错误。
///
/// # 参数
/// - `error`: 图像资产编码阶段返回的错误。
///
/// # 返回值
/// 负载无效映射为指向 IMAGE 的 `InvalidPayload`，缓冲区不足与分配失败原样对应。
fn encode_error_for_image_encoding(error: ImageAssetEncodeError) -> EncodeError {
    match error {
        ImageAssetEncodeError::InvalidPayload(_) => EncodeError::InvalidPayload {
            chunk_type: ChunkType::IMAGE,
        },
        ImageAssetEncodeError::BufferTooSmall { needed, available } => {
            EncodeError::BufferTooSmall { needed, available }
        }
        ImageAssetEncodeError::AllocationFailed => EncodeError::AllocationFailed,
    }
}
