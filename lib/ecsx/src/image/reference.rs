use super::{
    EncodedImageError, EncodedImageView, RawImageView, RawImageViewError, SurfaceDescriptor,
    SurfaceView,
};
use crate::media::{MediaPayload, MediaPayloadError, MediaSectionKind};
use crate::palette::ColorTableView;

#[cfg(test)]
mod tests;

/// 具有显式样本访问语义的借用 IMAGE 存储。
///
/// RAW 包含已校验的解码样本。Encoded 包含元数据，解码前需要另行进行分组、完整性和编解码器校验。公共元数据不代表可以直接访问样本或存在隐式分配。
///
/// ```
/// use ecsx::image::{ColorDescription, ImageRef, RawImageAsset, SampleLayout, SurfaceDescriptor};
///
/// let surface = SurfaceDescriptor::new(4, 1, SampleLayout::A8, ColorDescription::NONE).unwrap();
/// let bytes = RawImageAsset::new(surface, &[&[42; 4]]).encode().unwrap();
/// let image = ImageRef::open(&bytes).unwrap();
/// assert_eq!(image.surface(), surface);
/// assert_eq!(image.raw().unwrap().plane(0).unwrap().bytes(), &[42; 4]);
/// assert!(image.encoded().is_none());
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImageRef<'a> {
    Raw(SurfaceView<'a>),
    Encoded(EncodedImageView<'a>),
}

impl<'a> ImageRef<'a> {
    /// 打开一个 IMAGE 负载，不假定其在包含文件中的位置。
    pub fn open(payload: &'a [u8]) -> Result<Self, ImageReadError> {
        Self::from_payload(payload, None)
    }

    /// 立即检查 RAW 文件对齐；编码分组准备会使用保留的文件偏移执行对应的对齐检查。
    pub fn open_at(payload: &'a [u8], file_offset: u32) -> Result<Self, ImageReadError> {
        Self::from_payload(payload, Some(file_offset))
    }

    /// 返回该图像的表面描述符，不论其采用 RAW 还是编码存储。
    pub const fn surface(self) -> SurfaceDescriptor {
        match self {
            Self::Raw(image) => image.surface(),
            Self::Encoded(image) => image.surface(),
        }
    }

    /// 返回该图像借用的颜色表视图（若存在）。
    pub const fn color_table(self) -> Option<ColorTableView<'a>> {
        match self {
            Self::Raw(image) => image.color_table(),
            Self::Encoded(image) => image.color_table(),
        }
    }

    /// 直接借用样本，不进行解码或转换编码存储。
    pub const fn raw(self) -> Option<SurfaceView<'a>> {
        match self {
            Self::Raw(image) => Some(image),
            Self::Encoded(_) => None,
        }
    }

    /// 返回编码图像视图；若该图像为 RAW 存储则返回 `None`。
    pub const fn encoded(self) -> Option<EncodedImageView<'a>> {
        match self {
            Self::Raw(_) => None,
            Self::Encoded(image) => Some(image),
        }
    }

    /// 根据是否存在 CODINGS 区段，将负载分派给编码或 RAW 解析器。
    fn from_payload(payload: &'a [u8], file_offset: Option<u32>) -> Result<Self, ImageReadError> {
        let media = MediaPayload::open(payload).map_err(ImageReadError::Media)?;
        if media.section(MediaSectionKind::CODINGS).is_some() {
            EncodedImageView::from_media(media, file_offset)
                .map(Self::Encoded)
                .map_err(ImageReadError::Encoded)
        } else {
            RawImageView::from_media(media, file_offset)
                .map(|image| Self::Raw(image.view()))
                .map_err(ImageReadError::Raw)
        }
    }
}

impl<'a> From<SurfaceView<'a>> for ImageRef<'a> {
    /// 将借用表面视图包装为 RAW 图像引用。
    fn from(image: SurfaceView<'a>) -> Self {
        Self::Raw(image)
    }
}

impl<'a> From<EncodedImageView<'a>> for ImageRef<'a> {
    /// 将编码图像视图包装为编码图像引用。
    fn from(image: EncodedImageView<'a>) -> Self {
        Self::Encoded(image)
    }
}

/// 公共封装或所选 IMAGE 存储契约中的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ImageReadError {
    Media(MediaPayloadError),
    Raw(RawImageViewError),
    Encoded(EncodedImageError),
}
