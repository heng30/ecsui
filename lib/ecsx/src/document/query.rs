use alloc::vec::Vec;
use core::fmt;
use core::iter::FusedIterator;
use core::slice;

use super::payload::{encode_error_for_image, resolve_node_payload};
use super::{ChunkNode, Document, DocumentChunkMut, DocumentState, EncodeError, PayloadStorage};
use crate::{ChunkFlags, ChunkId, ChunkType};

/// 文档负载的逻辑来源。
///
/// 来源与文档是借用还是拥有其输入内存分配无关。该表示保持私有，以封装文档内部实现。
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct PayloadOrigin(u8);

impl PayloadOrigin {
    /// 保留自打开文档时输入数据的负载。
    pub const ORIGINAL_SOURCE: Self = Self(0);
    /// 独立于文档输入来源借用的字节。
    pub const BORROWED: Self = Self(1);
    /// 由文档独立拥有、与输入来源无关的字节。
    pub const OWNED: Self = Self(2);
    /// 由结构化负载表示生成的字节。
    pub const SYNTHESIZED: Self = Self(3);
}

impl fmt::Debug for PayloadOrigin {
    /// 将来源标签格式化为稳定的名称字符串。
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match *self {
            Self::ORIGINAL_SOURCE => "OriginalSource",
            Self::BORROWED => "Borrowed",
            Self::OWNED => "Owned",
            Self::SYNTHESIZED => "Synthesized",
            _ => "Unknown",
        };
        formatter.write_str(name)
    }
}

/// 可编辑文档中单个分块的不可变视图。
#[derive(Clone, Copy)]
pub struct DocumentChunkRef<'a> {
    document: &'a Document<'a>,
    node: &'a ChunkNode<'a>,
}

impl<'a> DocumentChunkRef<'a> {
    /// 返回该分块所属的文档引用。
    pub(super) const fn document(&self) -> &'a Document<'a> {
        self.document
    }

    /// 返回该分块底层节点的引用。
    pub(super) const fn node(&self) -> &'a ChunkNode<'a> {
        self.node
    }

    /// 返回该分块的稳定身份。
    pub const fn id(&self) -> ChunkId {
        self.node.id
    }

    /// 返回该分块的分块类型。
    pub const fn chunk_type(&self) -> ChunkType {
        self.node.chunk_type
    }

    /// 返回该分块的标志位。
    pub const fn flags(&self) -> ChunkFlags {
        self.node.flags
    }

    /// 返回该分块负载的来源，由底层存储方式映射得到。
    pub const fn payload_origin(&self) -> PayloadOrigin {
        match &self.node.payload {
            PayloadStorage::SourceRange(_) => PayloadOrigin::ORIGINAL_SOURCE,
            PayloadStorage::Borrowed(_) => PayloadOrigin::BORROWED,
            PayloadStorage::Owned(_) => PayloadOrigin::OWNED,
            PayloadStorage::PromotedFlat => PayloadOrigin::SYNTHESIZED,
        }
    }

    /// 当编码后的负载字节已经存在时返回这些字节。
    pub fn payload_bytes(&self) -> Option<&'a [u8]> {
        resolve_node_payload(self.document, self.node).ok()?.bytes()
    }

    /// 返回编码后的负载长度。
    ///
    /// 可失败的结果也支持那些需要先规划编码长度、再物化字节的负载表示。
    pub fn payload_len(&self) -> Result<usize, EncodeError> {
        resolve_node_payload(self.document, self.node)
            .map_err(encode_error_for_image)?
            .encoded_len()
    }

    /// 将完整的编码后负载复制到调用方提供的存储中。
    ///
    /// 校验失败或 `out` 过短时输出保持不变；返回负载长度之后的字节不会被改动。
    pub fn copy_payload_into(&self, out: &mut [u8]) -> Result<usize, EncodeError> {
        resolve_node_payload(self.document, self.node)
            .map_err(encode_error_for_image)?
            .copy_into(out)
    }

    /// 在计算完整大小后物化编码后的负载。
    pub fn payload_to_vec(&self) -> Result<Vec<u8>, EncodeError> {
        resolve_node_payload(self.document, self.node)
            .map_err(encode_error_for_image)?
            .to_vec()
    }
}

/// 按表顺序惰性遍历文档分块的迭代器。
#[derive(Clone)]
pub struct ChunkIter<'a> {
    document: &'a Document<'a>,
    nodes: slice::Iter<'a, ChunkNode<'a>>,
}

impl<'a> ChunkIter<'a> {
    /// 基于文档和节点切片创建分块迭代器。
    fn new(document: &'a Document<'a>, nodes: &'a [ChunkNode<'a>]) -> Self {
        Self {
            document,
            nodes: nodes.iter(),
        }
    }

    /// 为单个节点构造分块视图。
    fn view(&self, node: &'a ChunkNode<'a>) -> DocumentChunkRef<'a> {
        DocumentChunkRef {
            document: self.document,
            node,
        }
    }
}

impl<'a> Iterator for ChunkIter<'a> {
    type Item = DocumentChunkRef<'a>;

    /// 返回下一个分块视图，迭代结束时返回 `None`。
    fn next(&mut self) -> Option<Self::Item> {
        let node = self.nodes.next()?;
        Some(self.view(node))
    }

    /// 返回剩余分块数量的精确提示。
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.nodes.size_hint()
    }
}

impl DoubleEndedIterator for ChunkIter<'_> {
    /// 从尾部返回下一个分块视图。
    fn next_back(&mut self) -> Option<Self::Item> {
        let node = self.nodes.next_back()?;
        Some(self.view(node))
    }
}

impl ExactSizeIterator for ChunkIter<'_> {}
impl FusedIterator for ChunkIter<'_> {}

/// 仅遍历指定类型分块的惰性迭代器。
#[derive(Clone)]
pub struct ChunksOfType<'a> {
    inner: ChunkIter<'a>,
    chunk_type: ChunkType,
}

impl<'a> Iterator for ChunksOfType<'a> {
    type Item = DocumentChunkRef<'a>;

    /// 查找并返回下一个类型匹配的分块。
    fn next(&mut self) -> Option<Self::Item> {
        self.inner
            .find(|chunk| chunk.chunk_type() == self.chunk_type)
    }

    /// 返回剩余数量的保守估计，因为类型过滤会跳过不匹配的分块。
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.inner.len()))
    }
}

impl DoubleEndedIterator for ChunksOfType<'_> {
    /// 从尾部查找并返回类型匹配的分块。
    fn next_back(&mut self) -> Option<Self::Item> {
        self.inner
            .rfind(|chunk| chunk.chunk_type() == self.chunk_type)
    }
}

impl FusedIterator for ChunksOfType<'_> {}

impl<'source> Document<'source> {
    /// 按表顺序遍历所有分块，不进行内存分配。
    pub fn chunks(&self) -> ChunkIter<'_> {
        let nodes = match &self.state {
            DocumentState::Chunk(chunks) => chunks.chunks.as_slice(),
            DocumentState::Flat(_) => &[],
        };
        ChunkIter::new(self, nodes)
    }

    /// 按文档会话内的稳定身份查找分块。
    pub fn get(&self, id: ChunkId) -> Option<DocumentChunkRef<'_>> {
        self.chunks().find(|chunk| chunk.id() == id)
    }

    /// 查找分块以编辑其描述符或负载。
    pub fn get_mut(&mut self, id: ChunkId) -> Option<DocumentChunkMut<'_, 'source>> {
        let DocumentState::Chunk(chunks) = &self.state else {
            return None;
        };
        let index = chunks.chunks.iter().position(|node| node.id == id)?;
        Some(DocumentChunkMut::new(self, index))
    }

    /// 按表顺序遍历指定 `chunk_type` 的分块，不进行内存分配。
    pub fn chunks_of_type(&self, chunk_type: ChunkType) -> ChunksOfType<'_> {
        ChunksOfType {
            inner: self.chunks(),
            chunk_type,
        }
    }

    /// 返回当前选定的主分块身份（若存在）。
    pub const fn primary(&self) -> Option<ChunkId> {
        match &self.state {
            DocumentState::Chunk(chunks) => chunks.primary,
            DocumentState::Flat(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::*;
    use crate::document::{
        CriticalAssumption, RawChunkInput, RawChunkPolicy, RelocationAssumption,
    };
    use crate::header::{CHUNK_FILE_HEADER_LEN, CHUNK_TABLE_ENTRY_LEN, chunk_type};
    use crate::{
        ColorFormat, FlatImageInput, crc32, encode_chunks, encode_flat, image::ImageAccessError,
    };

    /// 构造显式声明可重定位且理解关键负载语义的原始分块策略。
    fn explicit_policy() -> RawChunkPolicy {
        RawChunkPolicy::infer()
            .with_relocation(RelocationAssumption::AssumeRelocatable)
            .with_critical_semantics(CriticalAssumption::AssumeCriticalUnderstood)
    }

    /// 改写编码后 CHUNK 文件的头部主分块类型并刷新头部 CRC32。
    fn set_primary(source: &mut [u8], chunk_type: u16) {
        source[20..22].copy_from_slice(&chunk_type.to_le_bytes());
        refresh_chunk_header_crc(source);
    }

    /// 重新计算并写回 CHUNK 文件头部前 40 字节的 CRC32。
    fn refresh_chunk_header_crc(source: &mut [u8]) {
        let checksum = crc32(&source[..40]);
        source[40..44].copy_from_slice(&checksum.to_le_bytes());
    }

    /// 返回 CHUNK 表中指定索引分块的负载在文件内的偏移。
    fn table_payload_offset(source: &[u8], index: usize) -> usize {
        let entry = CHUNK_FILE_HEADER_LEN + index * CHUNK_TABLE_ENTRY_LEN;
        u32::from_le_bytes(source[entry + 4..entry + 8].try_into().unwrap()) as usize
    }

    /// 收集分块视图迭代器中的所有分块身份。
    fn ids<'a>(iter: impl Iterator<Item = DocumentChunkRef<'a>>) -> Vec<ChunkId> {
        iter.map(|chunk| chunk.id()).collect()
    }

    /// 从临时文档引用中取出指定分块的负载字节，验证借用不依赖临时对象生命周期。
    fn bytes_from_temporary<'a>(document: &'a Document<'_>, id: ChunkId) -> Option<&'a [u8]> {
        document.get(id)?.payload_bytes()
    }

    /// 验证 FLAT 文档和新建空文档的分块查询结果均为空。
    #[test]
    fn flat_and_empty_chunk_documents_have_empty_queries() {
        let flat_source = encode_flat(&FlatImageInput {
            width: 1,
            height: 1,
            stride: 1,
            format: ColorFormat::A8,
            main: &[7],
            extra: None,
        });
        let flat = Document::open(&flat_source).unwrap();

        let new = Document::new();
        let id = ChunkId::new(0);
        for document in [&flat, &new] {
            assert_eq!(document.chunks().len(), 0);
            assert_eq!(document.chunks().size_hint(), (0, Some(0)));
            assert!(document.get(id).is_none());
            assert!(document.chunks_of_type(ChunkType::META).next().is_none());
            assert_eq!(document.primary(), None);
        }
    }

    /// 验证可变查询只能命中 CHUNK 布局中的分块成员。
    #[test]
    fn mutable_lookup_resolves_only_chunk_members() {
        let flat_source = encode_flat(&FlatImageInput {
            width: 1,
            height: 1,
            stride: 1,
            format: ColorFormat::A8,
            main: &[7],
            extra: None,
        });
        let mut flat = Document::open(&flat_source).unwrap();
        assert!(flat.get_mut(ChunkId::new(0)).is_none());

        let mut document = Document::new();
        let custom = ChunkType::new(0x8001).unwrap();
        let id = document
            .push_raw(
                RawChunkInput::new(custom, b"payload".as_slice()).with_policy(explicit_policy()),
            )
            .unwrap();
        let chunk = document.get(id).unwrap();
        assert!(matches!(
            chunk.image(),
            Err(ImageAccessError::UnexpectedChunkType { actual }) if actual == custom
        ));
        assert!(document.get_mut(ChunkId::new(99)).is_none());
        assert_eq!(document.get_mut(id).unwrap().id(), id);
    }

    /// 验证可变句柄可以原地编辑标志位与类型化负载。
    #[test]
    fn mutable_handle_edits_flags_and_typed_payload_in_place() {
        let mut original = crate::meta::Meta::new();
        original
            .push(crate::meta::MetaEntry::text("value", "old"))
            .unwrap();
        let mut replacement = crate::meta::Meta::new();
        replacement
            .push(crate::meta::MetaEntry::text("value", "new"))
            .unwrap();
        let mut document = Document::new();
        let id = document.push_meta(&original).unwrap();

        {
            let mut chunk = document.get_mut(id).unwrap();
            assert_eq!(chunk.id(), id);
            assert_eq!(chunk.chunk_type(), ChunkType::META);
            assert_eq!(chunk.flags(), ChunkFlags::NONE);
            chunk.set_flags(ChunkFlags::CRITICAL).unwrap();
            chunk.replace_meta(&replacement).unwrap();
            assert_eq!(chunk.chunk_type(), ChunkType::META);
            assert_eq!(chunk.flags(), ChunkFlags::CRITICAL);
        }

        let chunk = document.get(id).unwrap();
        assert_eq!(chunk.chunk_type(), ChunkType::META);
        assert_eq!(chunk.flags(), ChunkFlags::CRITICAL);
        assert_eq!(
            chunk.meta().unwrap().get_first("value").unwrap().value,
            crate::meta::MetaValueRef::Text("new")
        );
        assert!(document.is_dirty());

        document.remove(id).unwrap();
        assert!(document.get(id).is_none());
    }

    /// 验证写入与当前值相同的标志位不会把文档标记为脏。
    #[test]
    fn mutable_handle_keeps_no_op_flag_edits_clean() {
        let custom = ChunkType::new(0x8001).unwrap();
        let primary_type = ChunkType::new(0x8002).unwrap();
        let source = encode_chunks(&[
            (primary_type.raw(), 0, b"primary"),
            (custom.raw(), 0, b"payload"),
        ]);
        let mut document = Document::open(&source).unwrap();
        let id = ChunkId::new(1);

        {
            let mut chunk = document.get_mut(id).unwrap();
            chunk.set_flags(ChunkFlags::NONE).unwrap();
            assert_eq!(chunk.chunk_type(), custom);
            assert_eq!(chunk.flags(), ChunkFlags::NONE);
        }

        assert!(!document.is_dirty());
        assert_eq!(
            document.get(id).unwrap().payload_bytes(),
            Some(b"payload".as_slice())
        );
    }

    /// 验证顺序查询保留重复类型分块及其稳定身份。
    #[test]
    fn ordered_queries_preserve_duplicate_types_and_stable_ids() {
        let custom = ChunkType::new(0xbeef).unwrap();
        let mut source = encode_chunks(&[
            (custom.raw(), 0xa500, b"custom"),
            (chunk_type::FONT, 0x0100, b"first"),
            (chunk_type::META, 0, b"meta"),
            (chunk_type::FONT, 0x0200, b"second"),
        ]);
        set_primary(&mut source, chunk_type::FONT);
        let document = Document::open(&source).unwrap();

        let chunks: Vec<_> = document.chunks().collect();
        assert_eq!(chunks.len(), 4);
        assert_eq!(chunks[0].chunk_type(), custom);
        assert_eq!(chunks[0].flags().bits(), 0xa500);
        assert_eq!(chunks[0].payload_bytes(), Some(b"custom".as_slice()));
        assert_eq!(chunks[0].payload_len(), Ok(6));
        assert_eq!(chunks[0].payload_origin(), PayloadOrigin::ORIGINAL_SOURCE);

        let expected_ids: Vec<_> = (0..4).map(ChunkId::new).collect();
        assert_eq!(ids(document.chunks()), expected_ids);
        for (index, id) in expected_ids.iter().copied().enumerate() {
            assert_eq!(document.get(id).unwrap().id(), chunks[index].id());
        }
        assert!(document.get(ChunkId::new(100)).is_none());

        let fonts: Vec<_> = document.chunks_of_type(ChunkType::FONT).collect();
        assert_eq!(fonts.len(), 2);
        assert_eq!(fonts[0].id(), expected_ids[1]);
        assert_eq!(fonts[0].payload_bytes(), Some(b"first".as_slice()));
        assert_eq!(fonts[1].id(), expected_ids[3]);
        assert_eq!(fonts[1].payload_bytes(), Some(b"second".as_slice()));
        assert_eq!(document.primary(), Some(expected_ids[1]));
    }

    /// 验证主分块查询处理零值、过期类型、自定义及重复类型的情况。
    #[test]
    fn primary_query_handles_zero_stale_custom_and_duplicate_types() {
        let custom = ChunkType::new(0xbeef).unwrap();
        let chunks = [
            (chunk_type::META, 0, b"meta".as_slice()),
            (custom.raw(), 0, b"first".as_slice()),
            (custom.raw(), 0, b"second".as_slice()),
        ];

        for primary_type in [0, chunk_type::VECTOR] {
            let mut source = encode_chunks(&chunks);
            set_primary(&mut source, primary_type);
            let document = Document::open(&source).unwrap();
            assert_eq!(document.primary(), None);
            assert_eq!(document.chunks().len(), 3);
        }

        let mut custom_source = encode_chunks(&chunks);
        set_primary(&mut custom_source, custom.raw());
        let custom_document = Document::open(&custom_source).unwrap();
        assert_eq!(custom_document.primary(), Some(ChunkId::new(1)));
    }

    /// 验证分块迭代器可克隆、长度精确、可反向且融合。
    #[test]
    fn chunk_iterator_is_cloneable_exact_double_ended_and_fused() {
        /// 静态断言类型实现了所需迭代器 trait。
        fn assert_traits<T>()
        where
            T: Clone + DoubleEndedIterator + ExactSizeIterator + FusedIterator,
        {
        }

        assert_traits::<ChunkIter<'_>>();
        let source = encode_chunks(&[
            (chunk_type::META, 0, b"a"),
            (chunk_type::FONT, 0, b"b"),
            (chunk_type::VECTOR, 0, b"c"),
        ]);
        let document = Document::open(&source).unwrap();
        let mut iter = document.chunks();
        assert_eq!(iter.size_hint(), (3, Some(3)));
        assert_eq!(iter.len(), 3);
        assert_eq!(iter.next().unwrap().chunk_type(), ChunkType::META);
        assert_eq!(iter.len(), 2);

        let mut clone = iter.clone();
        assert_eq!(clone.next_back().unwrap().chunk_type(), ChunkType::VECTOR);
        assert_eq!(clone.len(), 1);
        assert_eq!(clone.next().unwrap().chunk_type(), ChunkType::FONT);
        assert!(clone.next().is_none());
        assert!(clone.next_back().is_none());
        assert!(clone.next().is_none());

        assert_eq!(iter.next_back().unwrap().chunk_type(), ChunkType::VECTOR);
        assert_eq!(iter.next().unwrap().chunk_type(), ChunkType::FONT);
        assert_eq!(iter.size_hint(), (0, Some(0)));
        assert!(iter.next().is_none());
        assert!(iter.next_back().is_none());
    }

    /// 验证类型过滤迭代器可克隆、可反向、融合且长度估计保守。
    #[test]
    fn type_filter_is_cloneable_double_ended_fused_and_conservatively_bounded() {
        /// 静态断言类型实现了所需 trait。
        fn assert_traits<T>()
        where
            T: Clone + DoubleEndedIterator + FusedIterator,
        {
        }

        assert_traits::<ChunksOfType<'_>>();
        let source = encode_chunks(&[
            (chunk_type::FONT, 0, b"first"),
            (chunk_type::META, 0, b"meta"),
            (chunk_type::FONT, 0, b"middle"),
            (chunk_type::VECTOR, 0, b"vector"),
            (chunk_type::FONT, 0, b"last"),
        ]);
        let document = Document::open(&source).unwrap();
        let mut fonts = document.chunks_of_type(ChunkType::FONT);
        assert_eq!(fonts.size_hint(), (0, Some(5)));
        assert_eq!(
            fonts.next().unwrap().payload_bytes(),
            Some(b"first".as_slice())
        );
        assert_eq!(fonts.size_hint(), (0, Some(4)));

        let mut clone = fonts.clone();
        assert_eq!(
            clone.next_back().unwrap().payload_bytes(),
            Some(b"last".as_slice())
        );
        assert_eq!(clone.size_hint(), (0, Some(3)));
        assert_eq!(
            clone.next().unwrap().payload_bytes(),
            Some(b"middle".as_slice())
        );
        assert!(clone.next().is_none());
        assert!(clone.next_back().is_none());
        assert!(clone.next().is_none());

        assert_eq!(
            fonts.next_back().unwrap().payload_bytes(),
            Some(b"last".as_slice())
        );
        assert_eq!(
            fonts.next().unwrap().payload_bytes(),
            Some(b"middle".as_slice())
        );
        assert_eq!(fonts.size_hint(), (0, Some(1)));
        assert!(fonts.next().is_none());
        assert_eq!(fonts.size_hint(), (0, Some(0)));
    }

    /// 验证源负载在重叠、空区间和不同来源下保持指针身份与来源标记。
    #[test]
    fn source_payloads_keep_pointer_identity_overlap_empty_ranges_and_provenance() {
        let source = encode_chunks(&[
            (chunk_type::META, 0, b"abcd"),
            (chunk_type::FONT, 0, b"xy"),
            (chunk_type::PALETTE, 0, b""),
        ]);
        let borrowed_pointer = source[table_payload_offset(&source, 0)..].as_ptr();
        let borrowed = Document::open(&source).unwrap();
        let first_id = ChunkId::new(0);
        let empty_id = ChunkId::new(2);
        assert_eq!(
            bytes_from_temporary(&borrowed, first_id).unwrap().as_ptr(),
            borrowed_pointer
        );
        assert_eq!(borrowed.get(first_id).unwrap().payload_len(), Ok(4));
        assert_eq!(
            borrowed.get(first_id).unwrap().payload_origin(),
            PayloadOrigin::ORIGINAL_SOURCE
        );
        assert_eq!(
            borrowed.get(empty_id).unwrap().payload_bytes(),
            Some(&[][..])
        );
        assert_eq!(borrowed.get(empty_id).unwrap().payload_len(), Ok(0));

        let owned_source = source.clone();
        let owned_pointer = owned_source[table_payload_offset(&owned_source, 1)..].as_ptr();
        let owned = Document::from_vec(owned_source).unwrap();
        let second = owned.get(ChunkId::new(1)).unwrap();
        assert_eq!(second.payload_bytes().unwrap().as_ptr(), owned_pointer);
        assert_eq!(second.payload_origin(), PayloadOrigin::ORIGINAL_SOURCE);

        let mut overlap_source = source;
        let first_start = table_payload_offset(&overlap_source, 0);
        let second_entry = CHUNK_FILE_HEADER_LEN + CHUNK_TABLE_ENTRY_LEN;
        overlap_source[second_entry + 4..second_entry + 8]
            .copy_from_slice(&((first_start + 1) as u32).to_le_bytes());
        overlap_source[second_entry + 8..second_entry + 12].copy_from_slice(&2u32.to_le_bytes());
        let overlap = Document::open(&overlap_source).unwrap();
        assert_eq!(
            overlap.get(ChunkId::new(0)).unwrap().payload_bytes(),
            Some(b"abcd".as_slice())
        );
        assert_eq!(
            overlap.get(ChunkId::new(1)).unwrap().payload_bytes(),
            Some(b"bc".as_slice())
        );
    }

    /// 验证公开查询句柄的大小不超出嵌入式大小预算。
    #[test]
    fn public_query_handles_stay_within_embedded_size_budgets() {
        let word = core::mem::size_of::<usize>();
        assert_eq!(core::mem::size_of::<PayloadOrigin>(), 1);
        assert!(core::mem::size_of::<DocumentChunkRef<'_>>() <= 3 * word);
        assert!(core::mem::size_of::<ChunkIter<'_>>() <= 4 * word);
        assert!(core::mem::size_of::<ChunksOfType<'_>>() <= 5 * word);
    }
}
