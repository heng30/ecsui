use super::payload::{ResolvedImagePlanes, ResolvedNodePayload, resolve_node_payload};
use super::{
    ChunkSet, Document, DocumentState, EditError, FlatRecord, PayloadStorage, SourceRange,
};
use crate::{ChunkFlags, ChunkType, FLAT_HEADER_LEN};

#[derive(Clone, Copy)]
pub(super) struct FlatCandidate<'a> {
    pub(super) image: ResolvedImagePlanes<'a>,
    storage: CandidateStorage,
}

#[derive(Clone, Copy)]
enum CandidateStorage {
    Promoted,
    Contiguous {
        main: SourceRange,
        extra: Option<SourceRange>,
    },
}

#[derive(Clone, Copy)]
struct DemotionPlan {
    image: crate::payload::image::ImageMeta,
    storage: CandidateStorage,
}

impl Document<'_> {
    /// 将一个可无损表示的 CHUNK IMAGE 转换为 FLAT 布局。
    ///
    /// 当前已是 FLAT 的文档是精确空操作并返回 `false`。CHUNK 文档必须
    /// 恰好包含一个无标志、未压缩的 IMAGE，且该节点必须是主分块。
    /// 状态变更前会校验 IMAGE 封装与平面大小。已有的源支撑、借用与拥有
    /// 存储保持原位；不会复制任何图像平面。
    ///
    /// 转换成功会使被移除的 CHUNK 身份失效。会话计数器保留，
    /// 因此后续提升会分配全新的 ID。
    pub fn demote_to_flat(&mut self) -> Result<bool, EditError> {
        self.ensure_mutable()?;
        match &self.state {
            DocumentState::Flat(_) => return Ok(false),
            DocumentState::Chunk(_) => {}
        }

        let plan = {
            let DocumentState::Chunk(chunks) = &self.state else {
                unreachable!("layout checked before FLAT demotion planning");
            };
            let candidate = flat_candidate(self, chunks)?;
            DemotionPlan {
                image: crate::payload::image::ImageMeta {
                    width: candidate.image.width,
                    height: candidate.image.height,
                    stride: candidate.image.stride,
                    format: candidate.image.format,
                },
                storage: candidate.storage,
            }
        };

        let record = {
            let DocumentState::Chunk(chunks) = &mut self.state else {
                unreachable!("layout checked before FLAT demotion commit");
            };
            let node = chunks
                .chunks
                .pop()
                .expect("validated demotion candidate must contain one node");
            match plan.storage {
                CandidateStorage::Promoted => {
                    debug_assert!(matches!(node.payload, PayloadStorage::PromotedFlat));
                    chunks
                        .promoted_flat
                        .take()
                        .expect("promoted payload tag requires its FLAT sidecar")
                }
                CandidateStorage::Contiguous { main, extra } => {
                    debug_assert!(!matches!(node.payload, PayloadStorage::PromotedFlat));
                    debug_assert!(chunks.promoted_flat.is_none());
                    FlatRecord::from_payload(plan.image, node.payload, main, extra)
                }
            }
        };
        self.state = DocumentState::Flat(record);
        self.dirty = true;
        Ok(true)
    }
}

/// 从 CHUNK 集合中挑选唯一可降级为 FLAT 的 IMAGE 节点并解析其平面信息。
///
/// # 参数
/// - `document`: 所属文档，用于解析节点负载。
/// - `chunks`: 待检查的 CHUNK 集合。
///
/// # 错误
/// 节点数量不为 1、类型/标志/主分块/可重定位条件不符、负载无法解析或
/// 尺寸溢出时返回 `EditError::NotRepresentableAsFlat`。
pub(super) fn flat_candidate<'document>(
    document: &'document Document<'_>,
    chunks: &'document ChunkSet<'_>,
) -> Result<FlatCandidate<'document>, EditError> {
    if chunks.chunks.len() != 1 {
        return Err(EditError::NotRepresentableAsFlat);
    }
    let node = &chunks.chunks[0];
    if node.chunk_type != ChunkType::IMAGE
        || node.flags != ChunkFlags::NONE
        || chunks.primary != Some(node.id)
        || !node.capability.is_relocatable()
    {
        return Err(EditError::NotRepresentableAsFlat);
    }

    let payload =
        resolve_node_payload(document, node).map_err(|_| EditError::NotRepresentableAsFlat)?;
    let image = payload
        .image_planes()
        .map_err(|_| EditError::NotRepresentableAsFlat)?;
    let file_size = (FLAT_HEADER_LEN as u32)
        .checked_add(image.main_size)
        .and_then(|size| size.checked_add(image.extra_size))
        .ok_or(EditError::NotRepresentableAsFlat)?;
    usize::try_from(file_size).map_err(|_| EditError::NotRepresentableAsFlat)?;
    let storage = match payload {
        ResolvedNodePayload::PromotedImage(_) => CandidateStorage::Promoted,
        ResolvedNodePayload::Contiguous { bytes, .. } => contiguous_plane_ranges(bytes, image)?,
    };
    Ok(FlatCandidate { image, storage })
}

/// 把连续负载中的主平面与可选扩展平面转换为相对负载起点的源范围。
///
/// # 参数
/// - `payload`: 连续负载字节切片。
/// - `image`: 已解析的图像平面信息。
///
/// # 错误
/// 平面地址不相对于负载起点或范围越界时返回 `EditError::NotRepresentableAsFlat`。
fn contiguous_plane_ranges(
    payload: &[u8],
    image: ResolvedImagePlanes<'_>,
) -> Result<CandidateStorage, EditError> {
    let range = |bytes: &[u8]| {
        let start = (bytes.as_ptr() as usize)
            .checked_sub(payload.as_ptr() as usize)
            .ok_or(EditError::NotRepresentableAsFlat)?;
        SourceRange::checked(start, bytes.len(), payload.len())
            .ok_or(EditError::NotRepresentableAsFlat)
    };
    let main = range(image.main)?;
    let extra = image
        .extra
        .filter(|bytes| !bytes.is_empty())
        .map(range)
        .transpose()?;
    Ok(CandidateStorage::Contiguous { main, extra })
}
