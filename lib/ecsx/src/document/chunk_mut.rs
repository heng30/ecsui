use super::raw::RawChunkPolicy;
use super::{ChunkEdit, ChunkNode, Document, DocumentState, EditError};
use crate::extension::Extension;
use crate::font::Font;
use crate::frames::EncodedFrames;
use crate::meta::Meta;
use crate::palette::Palette;
use crate::scene::Scene;
use crate::{ChunkFlags, ChunkId, ChunkType};

/// 可编辑文档中单个分块的可变句柄。
///
/// 句柄在持有独占文档借用期间保持分块身份解析结果，
/// 因此描述符与负载编辑不会因并发的集合变更而使位置失效。
pub struct DocumentChunkMut<'document, 'source> {
    document: &'document mut Document<'source>,
    index: usize,
}

impl<'document, 'source> DocumentChunkMut<'document, 'source> {
    /// 创建指向文档指定分块下标的可变句柄。
    ///
    /// # 参数
    /// - `document`: 被借用的文档。
    /// - `index`: 分块在集合中的下标。
    pub(super) fn new(document: &'document mut Document<'source>, index: usize) -> Self {
        Self { document, index }
    }

    /// 返回句柄所指向分块的 ID。
    pub fn id(&self) -> ChunkId {
        self.node().id
    }

    /// 返回分块类型。
    pub fn chunk_type(&self) -> ChunkType {
        self.node().chunk_type
    }

    /// 返回分块标志。
    pub fn flags(&self) -> ChunkFlags {
        self.node().flags
    }

    /// 验证分块现有编码负载后修改分块标志。
    pub fn set_flags(&mut self, flags: ChunkFlags) -> Result<(), EditError> {
        self.document
            .set_flags_at(self.index, flags, RawChunkPolicy::infer())
    }

    /// 原子地替换类型、标志、负载与重写策略。
    pub fn replace_extension(&mut self, extension: Extension<'source>) -> Result<(), EditError> {
        self.document
            .replace_extension_at(self.index, extension.into_raw())
    }

    /// 用已校验的 IMAGE 负载替换当前分块。
    pub fn replace_image(
        &mut self,
        image: &(impl crate::image::ImageSource + ?Sized),
    ) -> Result<(), EditError> {
        let id = self.id();
        self.document.replace_image(id, image)
    }

    /// 在有界预检后用已编码样本替换 IMAGE 存储。
    /// 若与规范字节完全一致则视为空操作；有变化时只持有一份最终负载。
    pub fn replace_encoded_image(
        &mut self,
        image: &crate::image::EncodedImageAsset<'_>,
    ) -> Result<(), EditError> {
        let id = self.id();
        self.document.replace_encoded_image(id, image)
    }

    /// 用已校验的 FONT 负载替换当前分块。
    pub fn replace_font(&mut self, font: &Font) -> Result<(), EditError> {
        let id = self.id();
        self.document.replace_font(id, font)
    }

    /// 打开一个拥有所有权的 FONT 工作值，供显式提交。
    pub fn edit_font(self) -> Result<ChunkEdit<'document, 'source, Font>, EditError> {
        let id = self.id();
        let value = self.document.begin_font_edit(id)?;
        Ok(ChunkEdit::new(
            self.document,
            id,
            value,
            Document::replace_font,
        ))
    }

    /// 用已校验的 VECTOR 负载替换当前分块。
    pub fn replace_vector(&mut self, scene: &Scene) -> Result<(), EditError> {
        let id = self.id();
        self.document.replace_vector(id, scene)
    }

    /// 打开一个拥有所有权的 VECTOR 工作值，供显式提交。
    pub fn edit_vector(self) -> Result<ChunkEdit<'document, 'source, Scene>, EditError> {
        let id = self.id();
        let value = self.document.begin_vector_edit(id)?;
        Ok(ChunkEdit::new(
            self.document,
            id,
            value,
            Document::replace_vector,
        ))
    }

    /// 用已校验的 META 负载替换当前分块。
    pub fn replace_meta(&mut self, meta: &Meta) -> Result<(), EditError> {
        let id = self.id();
        self.document.replace_meta(id, meta)
    }

    /// 打开一个拥有所有权的 META 工作值，供显式提交。
    pub fn edit_meta(self) -> Result<ChunkEdit<'document, 'source, Meta>, EditError> {
        let id = self.id();
        let value = self.document.begin_meta_edit(id)?;
        Ok(ChunkEdit::new(
            self.document,
            id,
            value,
            Document::replace_meta,
        ))
    }

    /// 用已校验的 PALETTE 负载替换当前分块。
    pub fn replace_palette(&mut self, palette: &Palette) -> Result<(), EditError> {
        let id = self.id();
        self.document.replace_palette(id, palette)
    }

    /// 打开一个拥有所有权的 PALETTE 工作值，供显式提交。
    pub fn edit_palette(self) -> Result<ChunkEdit<'document, 'source, Palette>, EditError> {
        let id = self.id();
        let value = self.document.begin_palette_edit(id)?;
        Ok(ChunkEdit::new(
            self.document,
            id,
            value,
            Document::replace_palette,
        ))
    }

    /// 用已校验的 FRAMES 负载替换当前分块。
    pub fn replace_frames(&mut self, frames: EncodedFrames) -> Result<(), EditError> {
        let id = self.id();
        self.document.replace_frames(id, frames)
    }

    /// 返回句柄当前下标对应的分块节点。
    ///
    /// # Panic
    /// 仅对 CHUNK 文档调用；其他文档类型会 panic。
    fn node(&self) -> &ChunkNode<'source> {
        let DocumentState::Chunk(chunks) = &self.document.state else {
            unreachable!("mutable chunk handles are only created for CHUNK documents");
        };
        &chunks.chunks[self.index]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta::{MetaEntry, MetaValueRef};

    /// 验证类型化替换与显式编辑的作用域限定在当前句柄内。
    #[test]
    fn typed_replacement_and_explicit_edits_stay_scoped_to_the_handle() {
        let mut original = Meta::new();
        original.push(MetaEntry::text("name", "before")).unwrap();
        let mut document = Document::new();
        let id = document.push_meta(&original).unwrap();

        let mut replacement = Meta::new();
        replacement.push(MetaEntry::text("name", "after")).unwrap();
        document
            .get_mut(id)
            .unwrap()
            .replace_meta(&replacement)
            .unwrap();
        let mut edit = document.get_mut(id).unwrap().edit_meta().unwrap();
        edit.push(MetaEntry::text("kind", "asset")).unwrap();
        edit.commit().unwrap();

        let mut discarded = document.get_mut(id).unwrap().edit_meta().unwrap();
        discarded
            .push(MetaEntry::text("discarded", "true"))
            .unwrap();
        drop(discarded);

        let view = document.meta_at(id).unwrap();
        assert_eq!(view.len(), 2);
        assert_eq!(
            view.get_first("name").unwrap().value,
            MetaValueRef::Text("after")
        );
        assert_eq!(
            view.get_first("kind").unwrap().value,
            MetaValueRef::Text("asset")
        );
        assert!(view.get_first("discarded").is_none());
    }
}
